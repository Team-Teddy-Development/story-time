//! The spike a habit requires, and the saga that opens it: create the spike story, then link
//! it on the ledger row; a failed link discards the spike again. Rerunning it returns the open
//! spike the row already links instead of filing a second one.

use super::{ledger::Task, repository::LedgerRepository};

/// The trust pyramid a spike asks top down, most trusted first.
pub(crate) const PYRAMID: &str = "Ask each layer in order and stop at the first that holds.\n\n\
1. **What** (code): can the system make the task unnecessary, or can a utility do it?\n\
2. **Must** (static checks): if not, can a lint rule, type or CI check make the mistake impossible?\n\
3. **Prove** (tests and evidence): what test or neuter run shows the what or must works?\n\
4. **Why** (prose, decision record): write the reason only if a rule changed.\n\
5. **How** (prose, playbook): a runbook only until the what is live; it names the story that deletes it.";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SpikeDraft {
    pub(crate) toil: String,
    pub(crate) title: String,
    pub(crate) question: String,
    pub(crate) exit_criteria: Vec<String>,
}

/// The tracker port: where spike stories are filed.
pub(crate) trait SpikeTracker {
    /// Whether `id` is a spike story that is not done, split or archived.
    fn is_open(&self, id: &str) -> Result<bool, String>;
    /// Files the spike and returns its id.
    fn create(&self, draft: &SpikeDraft) -> Result<String, String>;
    /// Removes a spike this saga filed (compensation).
    fn discard(&self, id: &str) -> Result<(), String>;
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Opened {
    Created(String),
    Existing(String),
}

pub(crate) fn prefill(task: &Task) -> SpikeDraft {
    let id = &task.id;
    SpikeDraft {
        toil: id.clone(),
        title: format!("Spike: remove or keep the toil {id}"),
        question: format!(
            "Could \"{}\" (toil {id}, done by hand {} times) be removed or made a reusable utility, and should it be?",
            task.description,
            task.count()
        ),
        exit_criteria: vec![
            format!("Given the toil row {id}, when the answer is yes, then an estimated story that removes the task is linked with story toil set {id} --story <ID>"),
            format!("Given the toil row {id}, when the answer is no, then its reason (ending, judgment or cost) is recorded with story toil set {id} --no <REASON> --reason <TEXT>"),
        ],
    }
}

/// The saga. Step 1 files the spike, step 2 links it on the row; when step 2 fails, step 1 is
/// compensated by discarding the spike. A row that already links an open spike is returned
/// as it is.
pub(crate) fn open_spike(
    ledger: &dyn LedgerRepository,
    tracker: &dyn SpikeTracker,
    task_id: &str,
) -> Result<Opened, String> {
    let mut current = ledger.load()?.unwrap_or_default();
    let task = current.get(task_id).ok_or_else(|| {
        format!(
            "No toil row {task_id}. Record it first: story toil record {task_id} --evidence <URL>"
        )
    })?;
    if let Some(spike) = &task.spike {
        if tracker.is_open(spike)? {
            return Ok(Opened::Existing(spike.clone()));
        }
    }
    let id = tracker.create(&prefill(task))?;
    if let Some(task) = current.tasks.iter_mut().find(|t| t.id == task_id) {
        task.spike = Some(id.clone());
    }
    if let Err(error) = ledger.save(&current) {
        let undone = match tracker.discard(&id) {
            Ok(()) => format!("{id} was removed again"),
            Err(e) => format!("{id} could not be removed ({e}); delete it by hand"),
        };
        return Err(format!(
            "Could not link spike {id} on the toil row {task_id}: {error}. {undone}."
        ));
    }
    Ok(Opened::Created(id))
}

/// Accepting a spike filed for a toil row requires the row to name the removing story or a
/// recorded no.
pub(crate) fn accept_gate(row: Option<&Task>, spike: &str, task_id: &str) -> Result<(), String> {
    let Some(row) = row else {
        return Err(format!("{spike} was filed for the toil row {task_id}, but the ledger has no toil row {task_id}. Restore the row, or remove the toil field from {spike}."));
    };
    if row.story.is_some() || row.decision.is_some() {
        return Ok(());
    }
    Err(format!(
        "{spike} answers the toil row {task_id}, which names neither the story that removes the task nor a recorded no. Run story toil set {task_id} --story <ID>, or story toil set {task_id} --no ending|judgment|cost --reason <TEXT>, then accept {spike}."
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::toil::{
        ledger::{Decision, Ledger, NoReason, Occurrence},
        repository::InMemoryLedgerRepository,
    };
    use std::cell::RefCell;

    #[derive(Default)]
    struct FakeTracker {
        filed: RefCell<Vec<(String, SpikeDraft)>>,
        open: RefCell<Vec<String>>,
        discarded: RefCell<Vec<String>>,
    }
    impl SpikeTracker for FakeTracker {
        fn is_open(&self, id: &str) -> Result<bool, String> {
            Ok(self.open.borrow().iter().any(|o| o == id))
        }
        fn create(&self, draft: &SpikeDraft) -> Result<String, String> {
            let id = format!("ST-{}", 900 + self.filed.borrow().len());
            self.filed.borrow_mut().push((id.clone(), draft.clone()));
            self.open.borrow_mut().push(id.clone());
            Ok(id)
        }
        fn discard(&self, id: &str) -> Result<(), String> {
            self.open.borrow_mut().retain(|o| o != id);
            self.discarded.borrow_mut().push(id.into());
            Ok(())
        }
    }

    fn habit() -> Ledger {
        let mut ledger = Ledger::default();
        for day in 1..=3 {
            ledger
                .record(
                    "renumber-ids",
                    Some("Renumber colliding story ids"),
                    Occurrence {
                        date: format!("2026-12-0{day}"),
                        context: "x".into(),
                        evidence: "https://example.com".into(),
                    },
                )
                .unwrap();
        }
        ledger
    }

    #[test]
    fn the_spike_asks_could_and_should_and_has_both_exits() {
        let draft = prefill(habit().get("renumber-ids").unwrap());
        assert_eq!(draft.toil, "renumber-ids");
        assert_eq!(draft.title, "Spike: remove or keep the toil renumber-ids");
        assert!(draft.question.contains("Could"), "{}", draft.question);
        assert!(draft.question.contains("should"), "{}", draft.question);
        assert!(
            draft.question.contains("Renumber colliding story ids"),
            "{}",
            draft.question
        );
        assert!(draft.question.contains("3 times"), "{}", draft.question);
        assert_eq!(draft.exit_criteria.len(), 2);
        assert!(
            draft.exit_criteria[0].starts_with("Given")
                && draft.exit_criteria[0].contains("--story"),
            "{:?}",
            draft.exit_criteria
        );
        assert!(
            draft.exit_criteria[1].contains("--no")
                && draft.exit_criteria[1].contains("ending, judgment or cost"),
            "{:?}",
            draft.exit_criteria
        );
        for layer in ["What", "Must", "Prove", "Why", "How"] {
            assert!(
                PYRAMID.contains(&format!("**{layer}**")),
                "{layer} missing from the pyramid"
            );
        }
    }

    #[test]
    fn opening_a_spike_files_it_and_links_it_on_the_row() {
        let ledger = InMemoryLedgerRepository::with(habit());
        let tracker = FakeTracker::default();
        assert_eq!(
            open_spike(&ledger, &tracker, "renumber-ids"),
            Ok(Opened::Created("ST-900".into()))
        );
        let saved = ledger.ledger.borrow().clone().unwrap();
        assert_eq!(
            saved.get("renumber-ids").unwrap().spike.as_deref(),
            Some("ST-900")
        );
        assert_eq!(tracker.filed.borrow()[0].1.toil, "renumber-ids");
    }

    #[test]
    fn opening_it_again_returns_the_open_spike_without_filing_another() {
        let ledger = InMemoryLedgerRepository::with(habit());
        let tracker = FakeTracker::default();
        open_spike(&ledger, &tracker, "renumber-ids").unwrap();
        assert_eq!(
            open_spike(&ledger, &tracker, "renumber-ids"),
            Ok(Opened::Existing("ST-900".into()))
        );
        assert_eq!(tracker.filed.borrow().len(), 1);
        assert_eq!(ledger.saves.get(), 1);
    }

    #[test]
    fn a_linked_spike_that_closed_is_replaced_by_a_new_one() {
        let ledger = InMemoryLedgerRepository::with(habit());
        let tracker = FakeTracker::default();
        open_spike(&ledger, &tracker, "renumber-ids").unwrap();
        tracker.open.borrow_mut().clear();
        assert_eq!(
            open_spike(&ledger, &tracker, "renumber-ids"),
            Ok(Opened::Created("ST-901".into()))
        );
    }

    #[test]
    fn a_failed_link_discards_the_filed_spike() {
        let ledger = InMemoryLedgerRepository::with(habit());
        ledger.fail_saves.set(true);
        let tracker = FakeTracker::default();
        let error = open_spike(&ledger, &tracker, "renumber-ids").unwrap_err();
        assert!(
            error.contains("disk full") && error.contains("ST-900"),
            "{error}"
        );
        assert_eq!(*tracker.discarded.borrow(), ["ST-900"]);
        assert_eq!(
            ledger
                .ledger
                .borrow()
                .as_ref()
                .unwrap()
                .get("renumber-ids")
                .unwrap()
                .spike,
            None
        );
    }

    #[test]
    fn an_unknown_row_files_nothing() {
        let ledger = InMemoryLedgerRepository::default();
        let tracker = FakeTracker::default();
        let error = open_spike(&ledger, &tracker, "renumber-ids").unwrap_err();
        assert!(error.contains("story toil record renumber-ids"), "{error}");
        assert!(tracker.filed.borrow().is_empty());
    }

    #[test]
    fn accepting_needs_the_removing_story_or_a_recorded_no() {
        let mut row = habit().get("renumber-ids").unwrap().clone();
        let error = accept_gate(Some(&row), "ST-900", "renumber-ids").unwrap_err();
        assert!(
            error.contains("ST-900") && error.contains("--story") && error.contains("--no"),
            "{error}"
        );
        assert!(accept_gate(None, "ST-900", "renumber-ids")
            .unwrap_err()
            .contains("no toil row"));
        row.story = Some("ST-950".into());
        assert_eq!(accept_gate(Some(&row), "ST-900", "renumber-ids"), Ok(()));
        row.story = None;
        row.decision = Some(Decision {
            reason: NoReason::Ending,
            detail: "repo retires in Q1".into(),
            date: "2026-12-03".into(),
        });
        assert_eq!(accept_gate(Some(&row), "ST-900", "renumber-ids"), Ok(()));
    }
}
