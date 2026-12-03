//! The toil ledger: one row per routine task, each with the occurrences of it done by hand.

/// Where a task's fix lives on the trust pyramid, least trusted first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum Layer {
    How,
    MustProse,
    MustCheck,
    Prove,
    What,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Occurrence {
    pub(crate) date: String,
    pub(crate) context: String,
    pub(crate) evidence: String,
}

/// Why a spike answered "no": the task stays done by hand on purpose.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NoReason {
    /// The task is ending anyway.
    Ending,
    /// The task needs human judgment.
    Judgment,
    /// Automating it costs more than doing it by hand.
    Cost,
}

/// A recorded "no". It stops further spikes until its reason stops holding.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Decision {
    pub(crate) reason: NoReason,
    pub(crate) detail: String,
    pub(crate) date: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Status {
    Open,
    /// Finished: the task's playbook is deleted, not merely linked.
    Closed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Task {
    pub(crate) id: String,
    pub(crate) description: String,
    pub(crate) layer: Layer,
    pub(crate) status: Status,
    pub(crate) occurrences: Vec<Occurrence>,
    pub(crate) spike: Option<String>,
    pub(crate) story: Option<String>,
    pub(crate) check: Option<String>,
    pub(crate) playbook: Option<String>,
    pub(crate) decision: Option<Decision>,
}

impl Task {
    pub(crate) fn new(id: &str, description: &str) -> Self {
        Self {
            id: id.into(),
            description: description.into(),
            layer: Layer::How,
            status: Status::Open,
            occurrences: Vec::new(),
            spike: None,
            story: None,
            check: None,
            playbook: None,
            decision: None,
        }
    }
}

impl Layer {
    pub(crate) const ALL: [Layer; 5] = [
        Layer::How,
        Layer::MustProse,
        Layer::MustCheck,
        Layer::Prove,
        Layer::What,
    ];
    pub(crate) fn name(self) -> &'static str {
        match self {
            Layer::How => "how",
            Layer::MustProse => "must-prose",
            Layer::MustCheck => "must-check",
            Layer::Prove => "prove",
            Layer::What => "what",
        }
    }
    pub(crate) fn parse(name: &str) -> Result<Self, String> {
        Self::ALL
            .into_iter()
            .find(|l| l.name() == name)
            .ok_or_else(|| {
                format!(
                    "A toil layer is one of: {}; got \"{name}\".",
                    Self::ALL.map(Layer::name).join(", ")
                )
            })
    }
    /// Prose a person must read and carry out: the bottom of the pyramid.
    pub(crate) fn is_prose(self) -> bool {
        matches!(self, Layer::How | Layer::MustProse)
    }
}

impl NoReason {
    pub(crate) const ALL: [NoReason; 3] = [NoReason::Ending, NoReason::Judgment, NoReason::Cost];
    pub(crate) fn name(self) -> &'static str {
        match self {
            NoReason::Ending => "ending",
            NoReason::Judgment => "judgment",
            NoReason::Cost => "cost",
        }
    }
    pub(crate) fn parse(name: &str) -> Result<Self, String> {
        Self::ALL
            .into_iter()
            .find(|r| r.name() == name)
            .ok_or_else(|| {
                format!(
                    "A recorded no gives its reason as one of: {}; got \"{name}\".",
                    Self::ALL.map(NoReason::name).join(", ")
                )
            })
    }
}

impl Status {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Status::Open => "open",
            Status::Closed => "closed",
        }
    }
    pub(crate) fn parse(name: &str) -> Result<Self, String> {
        match name {
            "open" => Ok(Status::Open),
            "closed" => Ok(Status::Closed),
            _ => Err(format!("A toil status is open or closed; got \"{name}\".")),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Ledger {
    pub(crate) tasks: Vec<Task>,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Recorded {
    NewRow,
    NewOccurrence,
    SameSitting,
}

impl Task {
    pub(crate) fn count(&self) -> usize {
        self.occurrences.len()
    }
}

impl Ledger {
    pub(crate) fn get(&self, id: &str) -> Option<&Task> {
        self.tasks.iter().find(|t| t.id == id)
    }

    /// Adds a row or an occurrence. One task done for several items in one sitting counts
    /// once: an occurrence with the same date and context as a recorded one is not added.
    pub(crate) fn record(
        &mut self,
        id: &str,
        description: Option<&str>,
        occurrence: Occurrence,
    ) -> Result<Recorded, String> {
        check_id(id)?;
        check_occurrence(&occurrence)?;
        let Some(task) = self.tasks.iter_mut().find(|t| t.id == id) else {
            let description = description.map(str::trim).filter(|d| !d.is_empty());
            let mut task = Task::new(id, description.unwrap_or(id));
            task.occurrences.push(occurrence);
            self.tasks.push(task);
            return Ok(Recorded::NewRow);
        };
        let same_sitting =
            |o: &Occurrence| o.date == occurrence.date && o.context == occurrence.context;
        if task.occurrences.iter().any(same_sitting) {
            return Ok(Recorded::SameSitting);
        }
        task.occurrences.push(occurrence);
        Ok(Recorded::NewOccurrence)
    }
}

/// A task id is kebab-case: lowercase letters and digits, with single hyphens inside, at most
/// 64 characters, so it reads the same in a file name, a flag and a lint message.
pub(crate) fn check_id(id: &str) -> Result<(), String> {
    let valid = !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
        && !id.starts_with('-')
        && !id.ends_with('-')
        && !id.contains("--");
    if valid {
        Ok(())
    } else {
        Err(format!(
            "A toil task id is kebab-case, such as renumber-ids; got \"{id}\"."
        ))
    }
}

/// `YYYY-MM-DD`, a real date.
pub(crate) fn check_date(date: &str) -> Result<(), String> {
    chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d")
        .ok()
        .filter(|d| d.format("%Y-%m-%d").to_string() == date)
        .map(|_| ())
        .ok_or_else(|| format!("A toil date is YYYY-MM-DD; got \"{date}\"."))
}

fn check_occurrence(occurrence: &Occurrence) -> Result<(), String> {
    check_date(&occurrence.date)?;
    if occurrence.context.trim().is_empty() {
        return Err("An occurrence needs a context, such as the repository it happened in.".into());
    }
    if occurrence.evidence.trim().is_empty() {
        return Err("An occurrence needs --evidence: a link to the work done by hand.".into());
    }
    Ok(())
}

/// A change to one row from `story toil set`. `Some(None)` clears a link.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Patch {
    pub(crate) description: Option<String>,
    pub(crate) layer: Option<Layer>,
    pub(crate) status: Option<Status>,
    pub(crate) spike: Option<Option<String>>,
    pub(crate) story: Option<Option<String>>,
    pub(crate) check: Option<Option<String>>,
    pub(crate) playbook: Option<Option<String>>,
    pub(crate) decision: Option<Option<Decision>>,
}

impl Ledger {
    /// Applies `patch` to the row `id`. Returns whether anything changed, so a repeated set
    /// writes nothing.
    pub(crate) fn apply(&mut self, id: &str, patch: &Patch) -> Result<bool, String> {
        if let Some(Some(decision)) = &patch.decision {
            if decision.detail.trim().is_empty() {
                return Err("A recorded no needs its reason in words: --reason TEXT.".into());
            }
            check_date(&decision.date)?;
        }
        let task = self.tasks.iter_mut().find(|t| t.id == id).ok_or_else(|| {
            format!("No toil row {id}. Record it first: story toil record {id} --evidence <URL>")
        })?;
        let before = task.clone();
        if let Some(description) = patch
            .description
            .as_deref()
            .map(str::trim)
            .filter(|d| !d.is_empty())
        {
            task.description = description.into();
        }
        if let Some(layer) = patch.layer {
            task.layer = layer;
        }
        if let Some(status) = patch.status {
            task.status = status;
        }
        for (field, value) in [
            (&mut task.spike, &patch.spike),
            (&mut task.story, &patch.story),
            (&mut task.check, &patch.check),
            (&mut task.playbook, &patch.playbook),
        ] {
            if let Some(value) = value {
                *field = value.clone().filter(|v| !v.trim().is_empty());
            }
        }
        if let Some(decision) = &patch.decision {
            task.decision = decision.clone();
        }
        Ok(*task != before)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seen(date: &str, context: &str) -> Occurrence {
        Occurrence {
            date: date.into(),
            context: context.into(),
            evidence: format!("https://example.com/{date}/{context}"),
        }
    }

    #[test]
    fn recording_a_new_task_adds_a_row_with_one_occurrence() {
        let mut ledger = Ledger::default();
        let outcome = ledger.record(
            "renumber-ids",
            Some("Renumber colliding story ids"),
            seen("2026-12-03", "example-org/example-repo"),
        );
        assert_eq!(outcome, Ok(Recorded::NewRow));
        let task = ledger.get("renumber-ids").expect("row added");
        assert_eq!(task.count(), 1);
        assert_eq!(task.description, "Renumber colliding story ids");
        assert_eq!(task.layer, Layer::How);
    }

    #[test]
    fn recording_twice_on_the_same_day_and_context_counts_once() {
        let mut ledger = Ledger::default();
        let first = ledger.record(
            "renumber-ids",
            None,
            seen("2026-12-03", "example-org/example-repo"),
        );
        let second = ledger.record(
            "renumber-ids",
            None,
            seen("2026-12-03", "example-org/example-repo"),
        );
        assert_eq!(
            (first, second),
            (Ok(Recorded::NewRow), Ok(Recorded::SameSitting))
        );
        assert_eq!(ledger.get("renumber-ids").unwrap().count(), 1);
    }

    #[test]
    fn another_day_or_another_context_is_another_occurrence() {
        let mut ledger = Ledger::default();
        ledger
            .record("renumber-ids", None, seen("2026-12-01", "example-org/a"))
            .unwrap();
        assert_eq!(
            ledger.record("renumber-ids", None, seen("2026-12-02", "example-org/a")),
            Ok(Recorded::NewOccurrence)
        );
        assert_eq!(
            ledger.record("renumber-ids", None, seen("2026-12-02", "example-org/b")),
            Ok(Recorded::NewOccurrence)
        );
        assert_eq!(ledger.get("renumber-ids").unwrap().count(), 3);
    }

    #[test]
    fn a_row_without_a_description_is_described_by_its_id() {
        let mut ledger = Ledger::default();
        ledger
            .record("flip-status", None, seen("2026-12-03", "x"))
            .unwrap();
        assert_eq!(
            ledger.get("flip-status").unwrap().description,
            "flip-status"
        );
    }

    #[test]
    fn a_task_id_is_kebab_case() {
        let mut ledger = Ledger::default();
        for bad in ["", "Renumber", "renumber ids", "-x", "a/b"] {
            assert!(
                ledger.record(bad, None, seen("2026-12-03", "x")).is_err(),
                "{bad:?} accepted"
            );
        }
        assert!(ledger.tasks.is_empty());
    }

    #[test]
    fn an_occurrence_needs_a_date_and_evidence() {
        let mut ledger = Ledger::default();
        let mut no_evidence = seen("2026-12-03", "x");
        no_evidence.evidence.clear();
        assert!(ledger.record("a", None, no_evidence).is_err());
        assert!(ledger.record("a", None, seen("12/03/2026", "x")).is_err());
        assert!(ledger.tasks.is_empty());
    }

    fn one_row() -> Ledger {
        let mut ledger = Ledger::default();
        ledger
            .record("renumber-ids", None, seen("2026-12-03", "x"))
            .unwrap();
        ledger
    }

    #[test]
    fn a_patch_sets_links_layer_and_status() {
        let mut ledger = one_row();
        let patch = Patch {
            layer: Some(Layer::MustCheck),
            status: Some(Status::Closed),
            story: Some(Some("ST-250".into())),
            check: Some(Some("ci/ids.yml".into())),
            ..Patch::default()
        };
        assert_eq!(ledger.apply("renumber-ids", &patch), Ok(true));
        let task = ledger.get("renumber-ids").unwrap();
        assert_eq!(
            (task.layer, task.status),
            (Layer::MustCheck, Status::Closed)
        );
        assert_eq!(task.story.as_deref(), Some("ST-250"));
        assert_eq!(task.check.as_deref(), Some("ci/ids.yml"));
        assert_eq!(
            ledger.apply("renumber-ids", &patch),
            Ok(false),
            "a repeated set changes nothing"
        );
    }

    #[test]
    fn a_patch_clears_a_link_and_reopens_a_no() {
        let mut ledger = one_row();
        let no = Decision {
            reason: NoReason::Cost,
            detail: "cheap".into(),
            date: "2026-12-03".into(),
        };
        ledger
            .apply(
                "renumber-ids",
                &Patch {
                    decision: Some(Some(no)),
                    playbook: Some(Some("p.md".into())),
                    ..Patch::default()
                },
            )
            .unwrap();
        ledger
            .apply(
                "renumber-ids",
                &Patch {
                    decision: Some(None),
                    playbook: Some(None),
                    ..Patch::default()
                },
            )
            .unwrap();
        let task = ledger.get("renumber-ids").unwrap();
        assert_eq!((task.decision.clone(), task.playbook.clone()), (None, None));
    }

    #[test]
    fn a_patch_to_an_unknown_row_is_refused() {
        let error = Ledger::default()
            .apply("renumber-ids", &Patch::default())
            .unwrap_err();
        assert!(error.contains("story toil record renumber-ids"), "{error}");
    }

    #[test]
    fn a_no_needs_its_reason_in_words() {
        let mut ledger = one_row();
        let blank = Decision {
            reason: NoReason::Cost,
            detail: " ".into(),
            date: "2026-12-03".into(),
        };
        assert!(ledger
            .apply(
                "renumber-ids",
                &Patch {
                    decision: Some(Some(blank)),
                    ..Patch::default()
                }
            )
            .is_err());
    }
}
