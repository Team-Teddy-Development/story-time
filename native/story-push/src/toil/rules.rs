//! The toil lint codes `story lint` reports. Pure: the caller gathers the facts (the ledger,
//! the playbook files, which linked paths exist, the rendered table on disk, the story ids).

use super::{
    ledger::{Layer, Ledger, Status},
    render,
    settings::ToilSettings,
};
use crate::lint::Severity;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Playbook {
    /// Relative to the project root, as a row's `playbook` link names it.
    pub(crate) path: String,
    pub(crate) text: String,
}

pub(crate) struct Facts<'a> {
    pub(crate) ledger: &'a Ledger,
    pub(crate) settings: &'a ToilSettings,
    /// Whether the ledger file exists; without it and without a table, there is nothing to check.
    pub(crate) ledger_present: bool,
    /// The files in the configured playbook directory.
    pub(crate) playbooks: &'a [Playbook],
    /// Whether a path relative to the project root exists.
    pub(crate) exists: &'a dyn Fn(&str) -> bool,
    /// The rendered table as it is on disk, if the file exists.
    pub(crate) table: Option<&'a str>,
    pub(crate) story_ids: &'a [String],
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ToilFinding {
    pub(crate) rule: &'static str,
    pub(crate) severity: Severity,
    pub(crate) task: Option<String>,
    pub(crate) message: String,
}

pub(crate) fn lint(facts: &Facts) -> Vec<ToilFinding> {
    let mut findings = Vec::new();
    for task in &facts.ledger.tasks {
        let mut found = |rule, severity, message: String| {
            findings.push(ToilFinding {
                rule,
                severity,
                task: Some(task.id.clone()),
                message,
            })
        };
        if task.status == Status::Open
            && task.count() as u64 >= facts.settings.threshold
            && task.spike.is_none()
            && task.decision.is_none()
        {
            found(
                "toil.spike",
                facts.settings.spike_severity,
                format!(
                    "{} was done by hand {} times (threshold {}): a habit. Spike it: story new --type spike --toil {}, or record a no with its reason: story toil set {} --no ending|judgment|cost --reason TEXT.",
                    task.id,
                    task.count(),
                    facts.settings.threshold,
                    task.id,
                    task.id
                ),
            );
        }
        if task.status == Status::Closed {
            if let Some(playbook) = task.playbook.as_deref().filter(|p| (facts.exists)(p)) {
                found(
                    "toil.closed-with-playbook",
                    Severity::Error,
                    format!("{} is closed but its playbook {playbook} still exists. A row is finished when its playbook is deleted.", task.id),
                );
            }
        }
        if task.layer == Layer::MustProse && task.check.is_none() {
            found(
                "toil.must-is-prose",
                Severity::Warning,
                format!("{}'s only must is prose. Push it up: a lint rule, type or CI check, linked with story toil set {} --check PATH.", task.id, task.id),
            );
        }
    }
    for playbook in facts.playbooks {
        if !names_something(playbook, facts) {
            findings.push(ToilFinding {
                rule: "toil.orphan-playbook",
                severity: Severity::Error,
                task: None,
                message: format!(
                    "{} names no toil row and no story. A playbook lives only until the story that deletes it ships: name that story or the row it serves.",
                    playbook.path
                ),
            });
        }
    }
    if facts.ledger_present || facts.table.is_some() {
        let expected = render::table(facts.ledger);
        let message = match facts.table {
            Some(table) if table == expected => None,
            Some(_) => Some(format!("{} differs from the toil ledger: it is generated, never hand-edited. Run: story toil render", facts.settings.table)),
            None => Some(format!("{} is missing. Run: story toil render", facts.settings.table)),
        };
        if let Some(message) = message {
            findings.push(ToilFinding {
                rule: "toil.table-drift",
                severity: Severity::Error,
                task: None,
                message,
            });
        }
    }
    findings
}

/// A playbook names something when a row links it, or its text names a row id or a story id
/// as a whole word.
fn names_something(playbook: &Playbook, facts: &Facts) -> bool {
    let linked = facts
        .ledger
        .tasks
        .iter()
        .any(|t| t.playbook.as_deref() == Some(playbook.path.as_str()));
    linked
        || facts
            .ledger
            .tasks
            .iter()
            .any(|t| has_word(&playbook.text, &t.id))
        || facts
            .story_ids
            .iter()
            .any(|id| has_word(&playbook.text, id))
}

/// `word` appears in `text` with no letter, digit, `-` or `_` right before or after it.
fn has_word(text: &str, word: &str) -> bool {
    let part = |c: char| c.is_alphanumeric() || c == '-' || c == '_';
    text.match_indices(word).any(|(at, _)| {
        let before = text[..at].chars().next_back();
        let after = text[at + word.len()..].chars().next();
        !before.is_some_and(part) && !after.is_some_and(part)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::toil::{
        ledger::{Decision, Layer, NoReason, Occurrence, Status, Task},
        render,
    };

    fn row(id: &str, count: usize) -> Task {
        let mut task = Task::new(id, id);
        task.occurrences = (0..count)
            .map(|i| Occurrence {
                date: format!("2026-12-{:02}", i + 1),
                context: "x".into(),
                evidence: "https://example.com".into(),
            })
            .collect();
        task
    }

    fn settings(threshold: u64) -> ToilSettings {
        ToilSettings {
            threshold,
            ledger: "backlog/toil.toml".into(),
            table: "backlog/toil.md".into(),
            playbooks: "docs/playbooks".into(),
            spike_severity: Severity::Error,
        }
    }

    /// Lints `tasks` with an up-to-date table, no playbooks, and nothing on disk.
    fn run(tasks: Vec<Task>, settings: &ToilSettings) -> Vec<ToilFinding> {
        run_with(tasks, settings, &[], &|_| false, None)
    }

    fn run_with(
        tasks: Vec<Task>,
        settings: &ToilSettings,
        playbooks: &[Playbook],
        exists: &dyn Fn(&str) -> bool,
        table: Option<&str>,
    ) -> Vec<ToilFinding> {
        let ledger = Ledger { tasks };
        let rendered = render::table(&ledger);
        let stories = ["ST-001".to_owned()];
        lint(&Facts {
            ledger: &ledger,
            settings,
            ledger_present: true,
            playbooks,
            exists,
            table: Some(table.unwrap_or(&rendered)),
            story_ids: &stories,
        })
    }

    fn rules(findings: &[ToilFinding]) -> Vec<(&str, Option<&str>)> {
        findings
            .iter()
            .map(|f| (f.rule, f.task.as_deref()))
            .collect()
    }

    #[test]
    fn a_habit_without_a_spike_or_a_no_needs_a_spike() {
        assert_eq!(rules(&run(vec![row("renumber-ids", 2)], &settings(3))), []);
        let findings = run(vec![row("renumber-ids", 3)], &settings(3));
        assert_eq!(rules(&findings), [("toil.spike", Some("renumber-ids"))]);
        assert_eq!(findings[0].severity, Severity::Error);
        assert!(
            findings[0]
                .message
                .contains("story new --type spike --toil renumber-ids"),
            "{}",
            findings[0].message
        );
    }

    #[test]
    fn a_linked_spike_or_a_recorded_no_stops_the_spike_finding() {
        let mut spiked = row("renumber-ids", 4);
        spiked.spike = Some("ST-001".into());
        let mut declined = row("flip-status", 4);
        declined.decision = Some(Decision {
            reason: NoReason::Judgment,
            detail: "needs a reviewer".into(),
            date: "2026-12-03".into(),
        });
        assert_eq!(rules(&run(vec![spiked, declined], &settings(3))), []);
    }

    #[test]
    fn the_threshold_comes_from_settings() {
        assert_eq!(rules(&run(vec![row("a", 4)], &settings(5))), []);
        assert_eq!(
            rules(&run(vec![row("a", 5)], &settings(5))),
            [("toil.spike", Some("a"))]
        );
    }

    #[test]
    fn the_spike_finding_can_be_a_warning() {
        let mut lenient = settings(3);
        lenient.spike_severity = Severity::Warning;
        assert_eq!(
            run(vec![row("a", 3)], &lenient)[0].severity,
            Severity::Warning
        );
    }

    #[test]
    fn a_closed_row_whose_playbook_still_exists_is_not_finished() {
        let mut closed = row("re-register", 1);
        closed.status = Status::Closed;
        closed.playbook = Some("docs/playbooks/re-register.md".into());
        let exists = |p: &str| p == "docs/playbooks/re-register.md";
        let found = run_with(vec![closed.clone()], &settings(3), &[], &exists, None);
        assert_eq!(
            rules(&found),
            [("toil.closed-with-playbook", Some("re-register"))]
        );
        assert_eq!(rules(&run(vec![closed], &settings(3))), []);
    }

    #[test]
    fn a_playbook_that_names_no_row_and_no_story_is_an_orphan() {
        let playbooks = [
            Playbook {
                path: "docs/playbooks/orphan.md".into(),
                text: "# Do the thing\nSteps.\n".into(),
            },
            Playbook {
                path: "docs/playbooks/row.md".into(),
                text: "Until renumber-ids is automated:\n".into(),
            },
            Playbook {
                path: "docs/playbooks/story.md".into(),
                text: "Deleted by ST-001.\n".into(),
            },
            Playbook {
                path: "docs/playbooks/linked.md".into(),
                text: "No names here.\n".into(),
            },
            Playbook {
                path: "docs/playbooks/prefix.md".into(),
                text: "renumber-idsx and ST-0011 are other names.\n".into(),
            },
        ];
        let mut linked = row("flip-status", 1);
        linked.playbook = Some("docs/playbooks/linked.md".into());
        let found = run_with(
            vec![row("renumber-ids", 1), linked],
            &settings(3),
            &playbooks,
            &|_| true,
            None,
        );
        let orphans: Vec<&str> = found
            .iter()
            .filter(|f| f.rule == "toil.orphan-playbook")
            .map(|f| f.message.as_str())
            .collect();
        assert_eq!(orphans.len(), 2, "{orphans:?}");
        assert!(orphans[0].contains("docs/playbooks/orphan.md"));
        assert!(orphans[1].contains("docs/playbooks/prefix.md"));
    }

    #[test]
    fn a_must_that_is_only_prose_is_a_warning() {
        let mut prose = row("flip-status", 1);
        prose.layer = Layer::MustProse;
        let found = run(vec![prose.clone()], &settings(3));
        assert_eq!(rules(&found), [("toil.must-is-prose", Some("flip-status"))]);
        assert_eq!(found[0].severity, Severity::Warning);
        prose.check = Some(".github/workflows/status.yml".into());
        assert_eq!(rules(&run(vec![prose], &settings(3))), []);
    }

    #[test]
    fn a_hand_edited_or_missing_table_fails() {
        let edited = format!(
            "{}| sneaky | row |\n",
            render::table(&Ledger {
                tasks: vec![row("a", 1)]
            })
        );
        let found = run_with(
            vec![row("a", 1)],
            &settings(3),
            &[],
            &|_| false,
            Some(&edited),
        );
        assert_eq!(rules(&found), [("toil.table-drift", None)]);
        assert!(
            found[0].message.contains("story toil render"),
            "{}",
            found[0].message
        );

        let ledger = Ledger {
            tasks: vec![row("a", 1)],
        };
        let missing = lint(&Facts {
            ledger: &ledger,
            settings: &settings(3),
            ledger_present: true,
            playbooks: &[],
            exists: &|_| false,
            table: None,
            story_ids: &[],
        });
        assert_eq!(rules(&missing), [("toil.table-drift", None)]);
    }

    #[test]
    fn a_project_without_a_ledger_or_table_has_no_toil_findings() {
        let empty = Ledger::default();
        let found = lint(&Facts {
            ledger: &empty,
            settings: &settings(3),
            ledger_present: false,
            playbooks: &[],
            exists: &|_| false,
            table: None,
            story_ids: &[],
        });
        assert_eq!(found, []);
    }
}
