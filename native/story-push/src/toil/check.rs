//! The toil lint rules `story lint` runs over the whole backlog.

use super::{ledger::Ledger, load, render, Files, Settings};
use crate::lint::{Finding, Severity};
use std::{collections::HashSet, path::Path};

/// What a toil rule needs to know about one story.
pub(crate) struct StoryRef<'a> {
    pub(crate) id: &'a str,
    pub(crate) kind: &'a str,
    pub(crate) status: &'a str,
    pub(crate) toil: Option<&'a str>,
}

fn finding(rule: &'static str, severity: Severity, message: String) -> Finding {
    Finding {
        rule,
        invest: "-",
        severity,
        message,
    }
}

/// Every toil finding, or `None` when the project uses no toil feature at all (no ledger, no
/// playbook directory, no story filed for a toil row), so such a backlog lints as before.
pub(crate) fn findings(
    files: &dyn Files,
    settings: &Settings,
    root: &Path,
    stories: &[StoryRef],
) -> Result<Option<Vec<Finding>>, String> {
    let has_ledger = files.exists(&settings.ledger);
    let linked: Vec<&StoryRef> = stories.iter().filter(|s| s.toil.is_some()).collect();
    if !has_ledger && settings.playbook_dir.is_none() && linked.is_empty() {
        return Ok(None);
    }
    let ledger = load(files, settings)?;
    let mut out = Vec::new();
    rows(&ledger, settings, files, root, &mut out);
    if has_ledger {
        table(&ledger, settings, files, &mut out)?;
    }
    if let Some(dir) = &settings.playbook_dir {
        orphans(&ledger, dir, root, files, stories, &mut out)?;
    }
    spikes(&ledger, &linked, &mut out);
    Ok(Some(out))
}

fn rows(
    ledger: &Ledger,
    settings: &Settings,
    files: &dyn Files,
    root: &Path,
    out: &mut Vec<Finding>,
) {
    for row in ledger.by_count() {
        if row.needs_spike(settings.threshold) {
            out.push(finding(
                "toil.spike",
                settings.spike,
                format!(
                    "{} was done by hand {} times (threshold {}). File a time-boxed spike: story new --type spike --toil {} --title \"...\", or record a no: story toil set {} --no \"<reason>\".",
                    row.id, row.count(), settings.threshold, row.id, row.id
                ),
            ));
        }
        if let Some(playbook) = row.playbook.as_deref().filter(|_| row.closed) {
            if files.exists(&root.join(playbook)) {
                out.push(finding(
                    "toil.closed-with-playbook",
                    Severity::Error,
                    format!("{} is closed but its playbook {playbook} still exists. A row is finished when its playbook is deleted.", row.id),
                ));
            }
        }
        if row.layer == "must-prose" {
            out.push(finding(
                "toil.must-is-prose",
                Severity::Warning,
                format!("{}'s only must is prose. Push it up to a lint rule, type or CI check (layer must-check).", row.id),
            ));
        }
    }
}

fn table(
    ledger: &Ledger,
    settings: &Settings,
    files: &dyn Files,
    out: &mut Vec<Finding>,
) -> Result<(), String> {
    let expected = render(ledger, settings);
    let message = match files.read(&settings.table)? {
        Some(actual) if actual == expected => return Ok(()),
        Some(_) => format!("{} differs from the ledger. It is generated, never hand-edited: run story toil render.", settings.table.display()),
        None => format!("{} is missing. Run story toil render.", settings.table.display()),
    };
    out.push(finding("toil.table-edited", Severity::Error, message));
    Ok(())
}

/// `true` when `text` names `word` as a whole token: no letter, digit or hyphen on either side.
fn names(text: &str, word: &str) -> bool {
    let inner = |c: char| c.is_ascii_alphanumeric() || c == '-';
    text.match_indices(word).any(|(at, _)| {
        let before = text[..at].chars().next_back();
        let after = text[at + word.len()..].chars().next();
        !before.is_some_and(inner) && !after.is_some_and(inner)
    })
}

fn orphans(
    ledger: &Ledger,
    dir: &Path,
    root: &Path,
    files: &dyn Files,
    stories: &[StoryRef],
    out: &mut Vec<Finding>,
) -> Result<(), String> {
    let linked: HashSet<_> = ledger
        .rows
        .iter()
        .filter_map(|r| r.playbook.as_deref().map(|p| root.join(p)))
        .collect();
    for (path, text) in files.markdown_in(dir)? {
        let named = linked.contains(&path)
            || ledger.rows.iter().any(|r| names(&text, &r.id))
            || stories.iter().any(|s| names(&text, s.id));
        if !named {
            let shown = path.strip_prefix(root).unwrap_or(&path);
            out.push(finding(
                "toil.orphan-playbook",
                Severity::Error,
                format!("Playbook {} names no toil row and no story. Name the row it serves, or the story that deletes it.", shown.display()),
            ));
        }
    }
    Ok(())
}

fn spikes(ledger: &Ledger, linked: &[&StoryRef], out: &mut Vec<Finding>) {
    for story in linked
        .iter()
        .filter(|s| s.kind == "spike" && s.status == "done")
    {
        let task = story.toil.unwrap_or_default();
        let message = match ledger.get(task) {
            None => format!("{} is done and names toil row {task}, which the ledger does not have.", story.id),
            Some(row) if row.removed_by.is_some() || row.no.is_some() => continue,
            Some(_) => format!(
                "{} is done, but toil row {task} names no removing story and no recorded no. Run story toil set {task} --removed-by <id> or --no \"<reason>\".",
                story.id
            ),
        };
        out.push(finding("toil.spike-unresolved", Severity::Error, message));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::toil::{ledger::Occurrence, save, Memory};
    use serde_json::json;

    fn settings(toil: serde_json::Value) -> Settings {
        Settings::from(
            &json!({ "toil": toil }),
            Path::new("/r"),
            Path::new("/r/backlog"),
        )
    }

    fn ledger(days: usize) -> Ledger {
        let mut ledger = Ledger::default();
        for day in 1..=days {
            ledger
                .record(
                    "x",
                    None,
                    Occurrence {
                        date: format!("2026-12-0{day}"),
                        context: "a".into(),
                        evidence: "e".into(),
                    },
                )
                .unwrap();
        }
        ledger
    }

    fn rules(files: &Memory, s: &Settings, stories: &[StoryRef]) -> Vec<&'static str> {
        findings(files, s, Path::new("/r"), stories)
            .unwrap()
            .unwrap_or_default()
            .iter()
            .map(|f| f.rule)
            .collect()
    }

    #[test]
    fn nothing_to_say_without_toil() {
        let s = settings(json!({}));
        assert!(findings(&Memory::default(), &s, Path::new("/r"), &[])
            .unwrap()
            .is_none());
    }

    #[test]
    fn spike_fires_at_the_threshold() {
        let s = settings(json!({"threshold": 4}));
        let mut files = Memory::default();
        save(&mut files, &s, &ledger(3)).unwrap();
        assert!(rules(&files, &s, &[]).is_empty());
        save(&mut files, &s, &ledger(4)).unwrap();
        assert_eq!(rules(&files, &s, &[]), ["toil.spike"]);
    }

    #[test]
    fn whole_word_naming() {
        assert!(names("see renumber-ids.", "renumber-ids"));
        assert!(!names("see renumber-ids-v2", "renumber-ids"));
        assert!(names("until ST-1 ships", "ST-1"));
        assert!(!names("until ST-12 ships", "ST-1"));
    }

    #[test]
    fn a_done_spike_needs_an_answer() {
        let s = settings(json!({}));
        let mut files = Memory::default();
        let mut l = ledger(1);
        save(&mut files, &s, &l).unwrap();
        let story = StoryRef {
            id: "ST-2",
            kind: "spike",
            status: "done",
            toil: Some("x"),
        };
        assert_eq!(rules(&files, &s, &[story]), ["toil.spike-unresolved"]);
        l.get_mut("x").unwrap().no = Some("ends soon".into());
        save(&mut files, &s, &l).unwrap();
        let story = StoryRef {
            id: "ST-2",
            kind: "spike",
            status: "done",
            toil: Some("x"),
        };
        assert!(rules(&files, &s, &[story]).is_empty());
    }
}
