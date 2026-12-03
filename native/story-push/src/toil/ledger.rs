//! The toil ledger: one row per routine task done by hand, with the occurrences that count it.
//! Pure: parsing, counting and rendering never touch the file system.

use crate::toml_subset;
use serde_json::{json, Map, Value};

/// The trust pyramid's layers, bottom first: where a task's fix lives today.
pub(crate) const LAYERS: [&str; 5] = ["how", "must-prose", "must-check", "prove", "what"];
/// Layers that are still prose someone must read and carry out.
pub(crate) const PROSE: [&str; 2] = ["how", "must-prose"];

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Occurrence {
    pub(crate) date: String,
    pub(crate) context: String,
    pub(crate) evidence: String,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Row {
    pub(crate) id: String,
    pub(crate) description: String,
    pub(crate) layer: String,
    pub(crate) occurrences: Vec<Occurrence>,
    pub(crate) spike: Option<String>,
    pub(crate) removed_by: Option<String>,
    pub(crate) no: Option<String>,
    pub(crate) check: Option<String>,
    pub(crate) playbook: Option<String>,
    pub(crate) closed: bool,
}

impl Row {
    fn new(id: &str, description: Option<&str>) -> Self {
        Self {
            id: id.to_owned(),
            description: description.unwrap_or(id).to_owned(),
            layer: "how".into(),
            occurrences: Vec::new(),
            spike: None,
            removed_by: None,
            no: None,
            check: None,
            playbook: None,
            closed: false,
        }
    }
    pub(crate) fn count(&self) -> usize {
        self.occurrences.len()
    }
    /// The habit has been answered: a spike is linked or a "no" is recorded.
    pub(crate) fn answered(&self) -> bool {
        self.spike.is_some() || self.no.is_some()
    }
    pub(crate) fn needs_spike(&self, threshold: usize) -> bool {
        !self.closed && self.count() >= threshold && !self.answered()
    }
    pub(crate) fn status(&self) -> &'static str {
        if self.closed {
            "closed"
        } else if self.no.is_some() {
            "declined"
        } else if self.removed_by.is_some() {
            "removing"
        } else if self.spike.is_some() {
            "spiking"
        } else {
            "open"
        }
    }
    pub(crate) fn json(&self) -> Value {
        let mut out = Map::new();
        out.insert("id".into(), json!(self.id));
        out.insert("description".into(), json!(self.description));
        out.insert("layer".into(), json!(self.layer));
        out.insert("count".into(), json!(self.count()));
        out.insert("status".into(), json!(self.status()));
        for (key, value) in self.links() {
            out.insert(key.into(), json!(value));
        }
        out.insert("closed".into(), json!(self.closed));
        let occurrences = self
            .occurrences
            .iter()
            .map(|o| json!({"date": o.date, "context": o.context, "evidence": o.evidence}))
            .collect();
        out.insert("occurrences".into(), Value::Array(occurrences));
        Value::Object(out)
    }
    fn links(&self) -> Vec<(&'static str, &str)> {
        [
            ("spike", &self.spike),
            ("removed_by", &self.removed_by),
            ("no", &self.no),
            ("check", &self.check),
            ("playbook", &self.playbook),
        ]
        .into_iter()
        .filter_map(|(k, v)| v.as_deref().map(|v| (k, v)))
        .collect()
    }
}

/// What `record` did, for the caller's message and JSON.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Recorded {
    Created,
    Added,
    Unchanged,
}
impl Recorded {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Recorded::Created => "created",
            Recorded::Added => "added",
            Recorded::Unchanged => "unchanged",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Ledger {
    pub(crate) rows: Vec<Row>,
}

/// A task id: lowercase letters, digits and inner hyphens, such as `renumber-ids`.
pub(crate) fn valid_task_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && !id.starts_with('-')
        && !id.ends_with('-')
        && id
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
}

pub(crate) fn require_task_id(id: &str) -> Result<(), String> {
    if valid_task_id(id) {
        Ok(())
    } else {
        Err(format!(
            "\"{id}\" is not a task id. Use lowercase letters, digits and hyphens, such as renumber-ids."
        ))
    }
}

pub(crate) fn require_layer(layer: &str) -> Result<(), String> {
    if LAYERS.contains(&layer) {
        Ok(())
    } else {
        Err(format!(
            "Unknown layer \"{layer}\". Use one of: {}.",
            LAYERS.join(", ")
        ))
    }
}

impl Ledger {
    pub(crate) fn parse(text: &str) -> Result<Self, String> {
        let doc = toml_subset::parse(text)?;
        let tasks = match doc.get("task") {
            None => return Ok(Self::default()),
            Some(Value::Array(tasks)) => tasks,
            Some(_) => return Err("task must be an array of tables ([[task]]).".into()),
        };
        let mut rows: Vec<Row> = Vec::new();
        for (n, task) in tasks.iter().enumerate() {
            let row = row_from(task).map_err(|e| format!("task {}: {e}", n + 1))?;
            if rows.iter().any(|r| r.id == row.id) {
                return Err(format!("task \"{}\" appears twice.", row.id));
            }
            rows.push(row);
        }
        Ok(Self { rows })
    }

    pub(crate) fn get(&self, id: &str) -> Option<&Row> {
        self.rows.iter().find(|r| r.id == id)
    }
    pub(crate) fn get_mut(&mut self, id: &str) -> Option<&mut Row> {
        self.rows.iter_mut().find(|r| r.id == id)
    }

    /// Adds the row or the occurrence. One task done several times in one sitting counts once:
    /// an occurrence on the same date and context as an existing one changes nothing.
    pub(crate) fn record(
        &mut self,
        id: &str,
        description: Option<&str>,
        occurrence: Occurrence,
    ) -> Result<Recorded, String> {
        require_task_id(id)?;
        let mut action = Recorded::Added;
        if self.get(id).is_none() {
            self.rows.push(Row::new(id, description));
            action = Recorded::Created;
        }
        let row = self.get_mut(id).expect("row exists");
        if row
            .occurrences
            .iter()
            .any(|o| o.date == occurrence.date && o.context == occurrence.context)
        {
            return Ok(Recorded::Unchanged);
        }
        row.occurrences.push(occurrence);
        row.occurrences
            .sort_by(|a, b| (&a.date, &a.context).cmp(&(&b.date, &b.context)));
        Ok(action)
    }

    /// Rows by count, most first, then by id.
    pub(crate) fn by_count(&self) -> Vec<&Row> {
        let mut rows: Vec<&Row> = self.rows.iter().collect();
        rows.sort_by(|a, b| b.count().cmp(&a.count()).then(a.id.cmp(&b.id)));
        rows
    }

    /// How many rows sit at each layer, in pyramid order.
    pub(crate) fn layers(&self) -> Vec<(&'static str, usize)> {
        LAYERS
            .iter()
            .map(|l| (*l, self.rows.iter().filter(|r| r.layer == *l).count()))
            .collect()
    }
    pub(crate) fn prose(&self) -> usize {
        self.rows
            .iter()
            .filter(|r| PROSE.contains(&r.layer.as_str()))
            .count()
    }

    /// The ledger file, rows sorted by id, so equal ledgers write equal bytes.
    pub(crate) fn to_toml(&self) -> String {
        let mut rows: Vec<&Row> = self.rows.iter().collect();
        rows.sort_by(|a, b| a.id.cmp(&b.id));
        let mut out = String::from(
            "# Toil ledger: routine work done by hand. Change it with `story toil record` and\n\
             # `story toil set`; `story toil render` writes the markdown table beside it.\n",
        );
        for row in rows {
            out.push_str("\n[[task]]\n");
            out.push_str(&format!("id = {}\n", quote(&row.id)));
            out.push_str(&format!("description = {}\n", quote(&row.description)));
            out.push_str(&format!("layer = {}\n", quote(&row.layer)));
            for (key, value) in row.links() {
                out.push_str(&format!("{key} = {}\n", quote(value)));
            }
            if row.closed {
                out.push_str("closed = true\n");
            }
            out.push_str("occurrences = [\n");
            for o in &row.occurrences {
                out.push_str(&format!(
                    "  {{ date = {}, context = {}, evidence = {} }},\n",
                    quote(&o.date),
                    quote(&o.context),
                    quote(&o.evidence)
                ));
            }
            out.push_str("]\n");
        }
        out
    }

    /// The generated markdown table. Never hand-edited; `toil.table-edited` compares against it.
    pub(crate) fn to_markdown(&self, ledger_name: &str, threshold: usize) -> String {
        let mut out = format!(
            "<!-- Generated by `story toil render` from {ledger_name}. Do not edit by hand. -->\n\n\
             # Toil ledger\n\n\
             A task done by hand {threshold} times is a habit and needs a spike.\n\n\
             | Task | Count | Layer | Status | Spike | Removed by | No | Playbook | Description |\n\
             |---|---|---|---|---|---|---|---|---|\n"
        );
        for row in self.by_count() {
            let cell = |v: &Option<String>| v.as_deref().map(escape_cell).unwrap_or_default();
            out.push_str(&format!(
                "| {} | {} | {} | {} | {} | {} | {} | {} | {} |\n",
                row.id,
                row.count(),
                row.layer,
                row.status(),
                cell(&row.spike),
                cell(&row.removed_by),
                cell(&row.no),
                cell(&row.playbook),
                escape_cell(&row.description)
            ));
        }
        let layers = self
            .layers()
            .iter()
            .map(|(l, n)| format!("{l} {n}"))
            .collect::<Vec<_>>()
            .join(", ");
        out.push_str(&format!(
            "\nLayers: {layers}. {} of {} rows still prose.\n",
            self.prose(),
            self.rows.len()
        ));
        out
    }
}

fn quote(s: &str) -> String {
    serde_json::to_string(s).expect("a string serializes")
}

fn escape_cell(s: &str) -> String {
    s.replace('|', "\\|").replace(['\n', '\r'], " ")
}

fn text_field(task: &Value, key: &str) -> Result<Option<String>, String> {
    match task.get(key) {
        None => Ok(None),
        Some(Value::String(s)) if s.trim().is_empty() => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.clone())),
        Some(_) => Err(format!("{key} must be a string.")),
    }
}

fn row_from(task: &Value) -> Result<Row, String> {
    let id = text_field(task, "id")?.ok_or("id is missing.")?;
    require_task_id(&id)?;
    let mut row = Row::new(&id, text_field(task, "description")?.as_deref());
    if let Some(layer) = text_field(task, "layer")? {
        require_layer(&layer)?;
        row.layer = layer;
    }
    row.spike = text_field(task, "spike")?;
    row.removed_by = text_field(task, "removed_by")?;
    row.no = text_field(task, "no")?;
    row.check = text_field(task, "check")?;
    row.playbook = text_field(task, "playbook")?;
    row.closed = match task.get("closed") {
        None => false,
        Some(Value::Bool(b)) => *b,
        Some(_) => return Err("closed must be true or false.".into()),
    };
    let none = Vec::new();
    let occurrences = match task.get("occurrences") {
        None => &none,
        Some(Value::Array(items)) => items,
        Some(_) => return Err("occurrences must be an array.".into()),
    }
    .iter()
    .map(|o| {
        let field = |k| text_field(o, k)?.ok_or(format!("an occurrence has no {k}."));
        Ok(Occurrence {
            date: field("date")?,
            context: field("context")?,
            evidence: field("evidence")?,
        })
    })
    .collect::<Result<_, String>>()?;
    row.occurrences = occurrences;
    Ok(row)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seen(date: &str, context: &str) -> Occurrence {
        Occurrence {
            date: date.into(),
            context: context.into(),
            evidence: "https://example.test/1".into(),
        }
    }

    #[test]
    fn same_day_and_context_counts_once() {
        let mut ledger = Ledger::default();
        let id = "renumber-ids";
        assert_eq!(
            ledger.record(id, None, seen("2026-12-01", "a")),
            Ok(Recorded::Created)
        );
        assert_eq!(
            ledger.record(id, None, seen("2026-12-01", "a")),
            Ok(Recorded::Unchanged)
        );
        assert_eq!(
            ledger.record(id, None, seen("2026-12-01", "b")),
            Ok(Recorded::Added)
        );
        assert_eq!(ledger.get(id).unwrap().count(), 2);
    }

    #[test]
    fn the_threshold_decides_when_a_spike_is_needed() {
        let mut ledger = Ledger::default();
        for day in ["01", "02", "03"] {
            ledger
                .record("x", None, seen(&format!("2026-12-{day}"), "a"))
                .unwrap();
        }
        let row = ledger.get_mut("x").unwrap();
        assert!(row.needs_spike(3));
        assert!(!row.needs_spike(5));
        row.no = Some("ends next month".into());
        assert!(!row.needs_spike(3));
    }

    #[test]
    fn the_file_round_trips_with_awkward_text() {
        let mut ledger = Ledger::default();
        ledger
            .record(
                "x",
                Some("a \"quoted\" | piped\nline"),
                seen("2026-12-01", "a"),
            )
            .unwrap();
        let row = ledger.get_mut("x").unwrap();
        row.no = Some("costs more \\ than by hand".into());
        row.closed = true;
        let text = ledger.to_toml();
        assert_eq!(Ledger::parse(&text).unwrap(), ledger);
    }

    #[test]
    fn bad_rows_are_refused() {
        assert!(Ledger::parse("[[task]]\nid = \"Bad\"\n").is_err());
        assert!(Ledger::parse("[[task]]\nid = \"x\"\nlayer = \"vibes\"\n").is_err());
        assert!(Ledger::parse("[[task]]\nid = \"x\"\n[[task]]\nid = \"x\"\n").is_err());
        assert_eq!(Ledger::parse("").unwrap(), Ledger::default());
    }
}
