//! The toil use cases that `story toil` and the MCP toil tools share. Each runs against the
//! ledger port, so the CLI and MCP adapters only parse arguments and format results; the
//! caller holds the repository write lock.

use super::{
    ledger::{Decision, Layer, NoReason, Occurrence, Patch, Recorded, Status, Task},
    repository::LedgerRepository,
};

pub(crate) struct RecordOutcome {
    pub(crate) recorded: Recorded,
    pub(crate) task: Task,
}

/// Adds a row or an occurrence and saves, unless nothing changed or this is a dry run.
pub(crate) fn record(
    repo: &dyn LedgerRepository,
    id: &str,
    description: Option<&str>,
    occurrence: Occurrence,
    dry_run: bool,
) -> Result<RecordOutcome, String> {
    let mut ledger = repo.load()?.unwrap_or_default();
    let recorded = ledger.record(id, description, occurrence)?;
    if !dry_run && recorded != Recorded::SameSitting {
        repo.save(&ledger)?;
    }
    let task = ledger.get(id).expect("recorded row").clone();
    Ok(RecordOutcome { recorded, task })
}

/// Applies `patch` and saves, unless nothing changed or this is a dry run. Returns whether
/// the row changed and the row as it is now.
pub(crate) fn set(
    repo: &dyn LedgerRepository,
    id: &str,
    patch: &Patch,
    dry_run: bool,
) -> Result<(bool, Task), String> {
    let mut ledger = repo.load()?.unwrap_or_default();
    let changed = ledger.apply(id, patch)?;
    if changed && !dry_run {
        repo.save(&ledger)?;
    }
    Ok((changed, ledger.get(id).expect("patched row").clone()))
}

/// The textual change of `story toil set` and `story_toil_set`, as given.
#[derive(Default)]
pub(crate) struct PatchInput<'a> {
    pub(crate) description: Option<&'a str>,
    pub(crate) layer: Option<&'a str>,
    pub(crate) status: Option<&'a str>,
    pub(crate) spike: Option<&'a str>,
    pub(crate) story: Option<&'a str>,
    pub(crate) check: Option<&'a str>,
    pub(crate) playbook: Option<&'a str>,
    /// `ending`, `judgment` or `cost` records a no; `none` clears one.
    pub(crate) no: Option<&'a str>,
    pub(crate) reason: Option<&'a str>,
    pub(crate) date: &'a str,
}

pub(crate) fn patch(input: &PatchInput) -> Result<Patch, String> {
    let link =
        |value: Option<&str>| value.map(|v| Some(v.trim().to_owned()).filter(|v| !v.is_empty()));
    let decision = match (input.no, input.reason) {
        (None, None) => None,
        (None, Some(_)) => return Err("A reason goes with a no: ending, judgment or cost.".into()),
        (Some("none"), _) => Some(None),
        (Some(reason), detail) => Some(Some(Decision {
            reason: NoReason::parse(reason)?,
            detail: detail
                .ok_or("A recorded no needs its reason in words.")?
                .to_owned(),
            date: input.date.to_owned(),
        })),
    };
    let patch = Patch {
        description: input.description.map(str::to_owned),
        layer: input.layer.map(Layer::parse).transpose()?,
        status: input.status.map(Status::parse).transpose()?,
        spike: link(input.spike),
        story: link(input.story),
        check: link(input.check),
        playbook: link(input.playbook),
        decision,
    };
    if patch == Patch::default() {
        return Err("Name at least one change.".into());
    }
    Ok(patch)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::toil::repository::InMemoryLedgerRepository;

    fn seen(date: &str) -> Occurrence {
        Occurrence {
            date: date.into(),
            context: "x".into(),
            evidence: "https://example.com".into(),
        }
    }

    #[test]
    fn a_repeated_record_saves_once() {
        let repo = InMemoryLedgerRepository::default();
        record(&repo, "a", None, seen("2026-12-01"), false).unwrap();
        let again = record(&repo, "a", None, seen("2026-12-01"), false).unwrap();
        assert_eq!(again.recorded, Recorded::SameSitting);
        assert_eq!(repo.saves.get(), 1);
    }

    #[test]
    fn a_dry_run_saves_nothing() {
        let repo = InMemoryLedgerRepository::default();
        let outcome = record(&repo, "a", None, seen("2026-12-01"), true).unwrap();
        assert_eq!(
            (outcome.recorded, outcome.task.count()),
            (Recorded::NewRow, 1)
        );
        assert_eq!(repo.saves.get(), 0);
        assert!(repo.ledger.borrow().is_none());
    }

    #[test]
    fn a_repeated_set_saves_once() {
        let repo = InMemoryLedgerRepository::default();
        record(&repo, "a", None, seen("2026-12-01"), false).unwrap();
        let change = patch(&PatchInput {
            story: Some("ST-9"),
            date: "2026-12-01",
            ..PatchInput::default()
        })
        .unwrap();
        assert!(set(&repo, "a", &change, false).unwrap().0);
        assert!(!set(&repo, "a", &change, false).unwrap().0);
        assert_eq!(repo.saves.get(), 2);
    }

    #[test]
    fn a_patch_is_parsed_from_text() {
        let no = patch(&PatchInput {
            no: Some("cost"),
            reason: Some("cheap"),
            date: "2026-12-01",
            ..PatchInput::default()
        })
        .unwrap();
        assert_eq!(no.decision.unwrap().unwrap().reason, NoReason::Cost);
        assert_eq!(
            patch(&PatchInput {
                no: Some("none"),
                date: "2026-12-01",
                ..PatchInput::default()
            })
            .unwrap()
            .decision,
            Some(None)
        );
        assert_eq!(
            patch(&PatchInput {
                spike: Some(""),
                date: "2026-12-01",
                ..PatchInput::default()
            })
            .unwrap()
            .spike,
            Some(None)
        );
        for bad in [
            PatchInput {
                date: "2026-12-01",
                ..PatchInput::default()
            },
            PatchInput {
                reason: Some("x"),
                date: "2026-12-01",
                ..PatchInput::default()
            },
            PatchInput {
                no: Some("cost"),
                date: "2026-12-01",
                ..PatchInput::default()
            },
            PatchInput {
                no: Some("maybe"),
                reason: Some("x"),
                date: "2026-12-01",
                ..PatchInput::default()
            },
            PatchInput {
                layer: Some("top"),
                date: "2026-12-01",
                ..PatchInput::default()
            },
        ] {
            assert!(patch(&bad).is_err());
        }
    }
}
