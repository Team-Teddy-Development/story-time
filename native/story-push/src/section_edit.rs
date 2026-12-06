//! Replacing named sections of a story (ST-208, ST-178): the domain rule behind the `sections`
//! argument of MCP `story_update`. It is pure: the caller checks the expected SHA-256, saves
//! the story, and (on a hosted server) proposes it as a reviewed pull request.

use crate::{
    lenient_story::{self, Js},
    lint,
};

/// The sections a writer may add or replace. Changelog and Evidence are history: only the
/// tools that append to them write them.
pub(crate) const WRITABLE: [&str; 7] = [
    "Story",
    "Persona",
    "Acceptance Criteria",
    "Test Plan",
    "Out of Scope",
    "Notes",
    "To plan",
];

/// Where a new section goes: before the first present section that follows it here.
const ORDER: [&str; 10] = [
    "Story",
    "Persona",
    "Acceptance Criteria",
    "Test Plan",
    "Out of Scope",
    "Notes",
    "To plan",
    "Images",
    "Evidence",
    "Changelog",
];

/// Statuses whose sections are history, not a plan to refine.
const CLOSED: [&str; 3] = ["done", "split", "archived"];

#[derive(Debug, PartialEq)]
pub(crate) enum Refusal {
    /// The section is not one of [`WRITABLE`].
    NotWritable(String),
    /// The text is empty, starts a new section, or (criteria) has no checkbox criterion.
    Invalid(String, String),
    /// The story is done, split or archived.
    Closed(String),
}

/// `story` with each named section set to its text, and one changelog line naming the
/// sections. Every other section and field, `updated` included, stay as they were.
pub(crate) fn replace(
    story: &Js,
    sections: &[(String, String)],
    note: Option<&str>,
    date: &str,
) -> Result<(Js, String), Refusal> {
    for (name, text) in sections {
        check(name, text)?;
    }
    let status = story.get("status").string();
    if CLOSED.contains(&status.as_str()) {
        return Err(Refusal::Closed(status));
    }
    let mut next_sections = story.get("sections").props().to_vec();
    for (name, text) in sections {
        let text = Js::Str(text.trim_end().to_owned());
        if next_sections.iter().any(|(k, _)| k == name) {
            Js::set(&mut next_sections, name, text);
        } else {
            let at = position(&next_sections, name);
            next_sections.insert(at, (name.clone(), text));
        }
    }
    let names: Vec<&str> = sections.iter().map(|(n, _)| n.as_str()).collect();
    let line = match note.map(lenient_story::trim).filter(|n| !n.is_empty()) {
        Some(note) => format!("edited sections {} \u{2014} {note}", names.join(", ")),
        None => format!("edited sections {}", names.join(", ")),
    };
    let mut next = story.props().to_vec();
    Js::set(&mut next, "sections", Js::Obj(next_sections));
    let mut next = lenient_story::append_changelog(&Js::Obj(next), &line, date)
        .props()
        .to_vec();
    Js::set(&mut next, "updated", story.get("updated").clone());
    Ok((Js::Obj(next), line))
}

fn check(name: &str, text: &str) -> Result<(), Refusal> {
    if !WRITABLE.contains(&name) {
        return Err(Refusal::NotWritable(name.to_owned()));
    }
    let invalid = |why: &str| Err(Refusal::Invalid(name.to_owned(), why.to_owned()));
    if lenient_story::trim(text).is_empty() {
        return invalid("the text is empty.");
    }
    if text.lines().any(|line| line.starts_with("## ")) {
        return invalid("the text starts another section with a \"## \" heading.");
    }
    if name == "Acceptance Criteria" {
        let probe = Js::Obj(vec![(
            "sections".into(),
            Js::Obj(vec![(name.into(), Js::Str(text.into()))]),
        )]);
        let criteria = lint::criteria(&probe);
        if criteria.is_empty() || criteria.iter().any(|(checkbox, _)| checkbox.is_none()) {
            return invalid(
                "write each criterion as a \"- [ ] Given ..., when ..., then ...\" item.",
            );
        }
    }
    Ok(())
}

fn position(sections: &[(String, Js)], name: &str) -> usize {
    let rank = |n: &str| ORDER.iter().position(|o| *o == n);
    let Some(mine) = rank(name) else {
        return sections.len();
    };
    sections
        .iter()
        .position(|(k, _)| rank(k).is_some_and(|r| r > mine))
        .unwrap_or(sections.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn story(status: &str) -> Js {
        Js::Obj(vec![
            ("id".into(), Js::Str("ST-001".into())),
            ("status".into(), Js::Str(status.into())),
            ("updated".into(), Js::Str("2026-11-01".into())),
            (
                "sections".into(),
                Js::Obj(vec![
                    ("Story".into(), Js::Str("As a user, I want it.".into())),
                    (
                        "Acceptance Criteria".into(),
                        Js::Str("- [ ] Given a, when b, then c".into()),
                    ),
                    ("Changelog".into(), Js::Str("- 2026-11-01 created".into())),
                ]),
            ),
        ])
    }
    fn names(s: &Js) -> Vec<String> {
        s.get("sections")
            .props()
            .iter()
            .map(|(k, _)| k.clone())
            .collect()
    }

    #[test]
    fn a_new_section_takes_its_place_and_one_line_names_every_section() {
        let edits = [
            ("Notes".to_owned(), "A note.\n".to_owned()),
            ("Test Plan".to_owned(), "- RED".to_owned()),
        ];
        let (next, line) =
            replace(&story("refined"), &edits, Some("review"), "2026-12-01").unwrap();
        assert_eq!(
            names(&next),
            [
                "Story",
                "Acceptance Criteria",
                "Test Plan",
                "Notes",
                "Changelog"
            ]
        );
        assert_eq!(next.get("sections").get("Notes").string(), "A note.");
        assert_eq!(line, "edited sections Notes, Test Plan \u{2014} review");
        assert_eq!(next.get("updated").string(), "2026-11-01");
        assert!(next
            .get("sections")
            .get("Changelog")
            .string()
            .ends_with("- 2026-12-01 edited sections Notes, Test Plan \u{2014} review"));
    }

    #[test]
    fn persona_is_written_after_story_and_named_in_the_changelog() {
        let edits = [
            (
                "Persona".to_owned(),
                "- Who: buyer\n- Sign in as: N/A\n- Playbook: derive\n- Success: receipt"
                    .to_owned(),
            ),
            ("Notes".to_owned(), "A note.".to_owned()),
        ];
        let (next, line) =
            replace(&story("refined"), &edits, Some("review"), "2026-12-01").unwrap();
        assert_eq!(
            names(&next),
            [
                "Story",
                "Persona",
                "Acceptance Criteria",
                "Notes",
                "Changelog"
            ]
        );
        assert_eq!(
            next.get("sections").get("Persona").string(),
            "- Who: buyer\n- Sign in as: N/A\n- Playbook: derive\n- Success: receipt"
        );
        assert_eq!(line, "edited sections Persona, Notes — review");
        let text = lenient_story::serialize(&next);
        let story_at = text.find("## Story\n").unwrap();
        let persona_at = text.find("## Persona\n").unwrap();
        let criteria_at = text.find("## Acceptance Criteria\n").unwrap();
        assert!(story_at < persona_at && persona_at < criteria_at, "{text}");
        assert!(text
            .trim_end()
            .ends_with("- 2026-12-01 edited sections Persona, Notes — review"));
    }

    #[test]
    fn history_closed_stories_and_bad_text_are_refused() {
        let one = |name: &str, text: &str| [(name.to_owned(), text.to_owned())];
        let s = story("refined");
        let refuse = |edits: &[(String, String)], st: &Js| {
            replace(st, edits, None, "2026-12-01").unwrap_err()
        };
        assert_eq!(
            refuse(&one("Changelog", "x"), &s),
            Refusal::NotWritable("Changelog".into())
        );
        assert_eq!(
            refuse(&one("Evidence", "x"), &s),
            Refusal::NotWritable("Evidence".into())
        );
        assert!(matches!(
            refuse(&one("Notes", " "), &s),
            Refusal::Invalid(..)
        ));
        assert!(matches!(
            refuse(&one("Notes", "a\n## Changelog"), &s),
            Refusal::Invalid(..)
        ));
        assert!(matches!(
            refuse(&one("Acceptance Criteria", "prose"), &s),
            Refusal::Invalid(..)
        ));
        assert!(matches!(
            refuse(&one("Acceptance Criteria", "- no box"), &s),
            Refusal::Invalid(..)
        ));
        assert_eq!(
            refuse(&one("Notes", "x"), &story("done")),
            Refusal::Closed("done".into())
        );
    }
}
