//! The ledger file (`backlog/toil.toml` by default): `[[task]]` tables in the TOML subset that
//! `toml_subset` reads, written back in one canonical order so a rewrite changes only what a
//! command changed.

use super::ledger::{
    check_date, check_id, Decision, Layer, Ledger, NoReason, Occurrence, Status, Task,
};
use crate::toml_subset;
use serde_json::{Map, Value};

const HEADER: &str = "# Toil ledger: routine tasks done by hand. Written by `story toil`; see `story toil --help`.\n";
const TASK_KEYS: [&str; 10] = [
    "id",
    "description",
    "layer",
    "status",
    "spike",
    "story",
    "check",
    "playbook",
    "decision",
    "occurrences",
];

pub(crate) fn decode(text: &str) -> Result<Ledger, String> {
    let document = toml_subset::parse(text)?;
    if let Some(key) = document
        .as_object()
        .and_then(|o| o.keys().find(|k| *k != "task"))
    {
        return Err(format!(
            "unknown top-level key \"{key}\"; the ledger holds [[task]] rows"
        ));
    }
    let rows = match document.get("task") {
        None => return Ok(Ledger::default()),
        Some(Value::Array(rows)) => rows,
        Some(_) => return Err("task must be [[task]] rows".into()),
    };
    let mut ledger = Ledger::default();
    for (i, row) in rows.iter().enumerate() {
        let task = task(row).map_err(|e| format!("task {}: {e}", i + 1))?;
        if ledger.get(&task.id).is_some() {
            return Err(format!(
                "task {}: the id \"{}\" is listed twice",
                i + 1,
                task.id
            ));
        }
        ledger.tasks.push(task);
    }
    Ok(ledger)
}

fn task(row: &Value) -> Result<Task, String> {
    let row = row.as_object().ok_or("a row is a table")?;
    if let Some(key) = row.keys().find(|k| !TASK_KEYS.contains(&k.as_str())) {
        return Err(format!("unknown key \"{key}\""));
    }
    let id = text(row, "id")?.ok_or("a row needs an id")?;
    check_id(&id)?;
    let mut task = Task::new(
        &id,
        &text(row, "description")?.unwrap_or_else(|| id.clone()),
    );
    if let Some(layer) = text(row, "layer")? {
        task.layer = Layer::parse(&layer)?;
    }
    if let Some(status) = text(row, "status")? {
        task.status = Status::parse(&status)?;
    }
    task.spike = text(row, "spike")?;
    task.story = text(row, "story")?;
    task.check = text(row, "check")?;
    task.playbook = text(row, "playbook")?;
    if let Some(decision) = row.get("decision") {
        let decision = decision.as_object().ok_or("decision is an inline table")?;
        let reason = text(decision, "reason")?.ok_or("decision needs a reason")?;
        let date = text(decision, "date")?.ok_or("decision needs a date")?;
        check_date(&date)?;
        task.decision = Some(Decision {
            reason: NoReason::parse(&reason)?,
            detail: text(decision, "detail")?.unwrap_or_default(),
            date,
        });
    }
    let occurrences = match row.get("occurrences") {
        None => &Vec::new(),
        Some(Value::Array(items)) => items,
        Some(_) => return Err("occurrences is a list".into()),
    };
    for item in occurrences {
        let item = item.as_object().ok_or("an occurrence is an inline table")?;
        let occurrence = Occurrence {
            date: text(item, "date")?.ok_or("an occurrence needs a date")?,
            context: text(item, "context")?.unwrap_or_default(),
            evidence: text(item, "evidence")?.unwrap_or_default(),
        };
        check_date(&occurrence.date)?;
        task.occurrences.push(occurrence);
    }
    Ok(task)
}

/// An optional string field; an empty string is the same as no value.
fn text(table: &Map<String, Value>, key: &str) -> Result<Option<String>, String> {
    match table.get(key) {
        None => Ok(None),
        Some(Value::String(s)) if s.is_empty() => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.clone())),
        Some(_) => Err(format!("{key} must be a string")),
    }
}

pub(crate) fn encode(ledger: &Ledger) -> String {
    let mut out = String::from(HEADER);
    for task in &ledger.tasks {
        out.push_str("\n[[task]]\n");
        let mut line =
            |key: &str, value: &str| out.push_str(&format!("{key} = {}\n", quote(value)));
        line("id", &task.id);
        line("description", &task.description);
        line("layer", task.layer.name());
        line("status", task.status.name());
        for (key, value) in [
            ("spike", &task.spike),
            ("story", &task.story),
            ("check", &task.check),
            ("playbook", &task.playbook),
        ] {
            if let Some(value) = value {
                line(key, value);
            }
        }
        if let Some(d) = &task.decision {
            out.push_str(&format!(
                "decision = {{ reason = {}, detail = {}, date = {} }}\n",
                quote(d.reason.name()),
                quote(&d.detail),
                quote(&d.date)
            ));
        }
        if task.occurrences.is_empty() {
            out.push_str("occurrences = []\n");
        } else {
            out.push_str("occurrences = [\n");
            for o in &task.occurrences {
                out.push_str(&format!(
                    "  {{ date = {}, context = {}, evidence = {} }},\n",
                    quote(&o.date),
                    quote(&o.context),
                    quote(&o.evidence)
                ));
            }
            out.push_str("]\n");
        }
    }
    out
}

/// A TOML basic string.
fn quote(value: &str) -> String {
    let mut out = String::from("\"");
    for c in value.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            c if c.is_control() => out.push_str(&format!("\\u{:04X}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::toil::ledger::{Decision, Layer, NoReason, Occurrence, Status, Task};

    fn sample() -> Ledger {
        let mut renumber = Task::new("renumber-ids", "Renumber colliding story ids \"by hand\"");
        renumber.occurrences = vec![
            Occurrence {
                date: "2026-12-01".into(),
                context: "example-org/example-repo".into(),
                evidence: "https://example.com/pr/1".into(),
            },
            Occurrence {
                date: "2026-12-02".into(),
                context: "example-org/example-repo".into(),
                evidence: "https://example.com/pr/2".into(),
            },
        ];
        renumber.spike = Some("ST-240".into());
        renumber.playbook = Some("docs/playbooks/renumber-ids.md".into());
        let mut flip = Task::new("flip-status", "Flip a document's status");
        flip.layer = Layer::MustProse;
        flip.status = Status::Closed;
        flip.check = Some("ci/status.yml".into());
        flip.decision = Some(Decision {
            reason: NoReason::Cost,
            detail: "Two minutes a month".into(),
            date: "2026-12-03".into(),
        });
        Ledger {
            tasks: vec![renumber, flip],
        }
    }

    #[test]
    fn a_ledger_round_trips_through_its_file() {
        let text = encode(&sample());
        assert_eq!(decode(&text), Ok(sample()), "{text}");
    }

    #[test]
    fn the_file_is_written_in_one_canonical_form() {
        let text = encode(&sample());
        assert!(text.starts_with("# Toil ledger"), "{text}");
        assert!(text.contains("[[task]]\nid = \"renumber-ids\"\n"), "{text}");
        assert!(
            text.contains("description = \"Renumber colliding story ids \\\"by hand\\\"\"\n"),
            "{text}"
        );
        assert!(text.contains("  { date = \"2026-12-01\", context = \"example-org/example-repo\", evidence = \"https://example.com/pr/1\" },\n"), "{text}");
        assert!(text.contains("decision = { reason = \"cost\", detail = \"Two minutes a month\", date = \"2026-12-03\" }\n"), "{text}");
        assert_eq!(encode(&decode(&text).unwrap()), text);
    }

    #[test]
    fn an_empty_file_is_an_empty_ledger() {
        assert_eq!(decode(""), Ok(Ledger::default()));
        assert_eq!(decode("# nothing yet\n"), Ok(Ledger::default()));
    }

    #[test]
    fn a_bad_row_is_refused_with_its_reason() {
        let bad_layer = "[[task]]\nid = \"a\"\ndescription = \"A\"\nlayer = \"vibes\"\nstatus = \"open\"\noccurrences = []\n";
        assert!(decode(bad_layer).unwrap_err().contains("layer"));
        let duplicate =
            "[[task]]\nid = \"a\"\noccurrences = []\n[[task]]\nid = \"a\"\noccurrences = []\n";
        assert!(decode(duplicate).unwrap_err().contains("twice"));
        let unknown = "[[task]]\nid = \"a\"\nowner = \"me\"\noccurrences = []\n";
        assert!(decode(unknown).unwrap_err().contains("owner"));
    }
}
