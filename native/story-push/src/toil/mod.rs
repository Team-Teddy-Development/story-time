//! ST-237: the toil ledger. Routine work done by hand is counted; a task that reaches the
//! threshold is a habit, and `story lint` asks for a time-boxed spike that ends in a story that
//! removes it or a recorded "no". The domain ([`ledger`], [`check`]) is pure behind [`Files`].

mod check;
pub mod cmd;
pub(crate) mod ledger;

pub(crate) use check::{findings, StoryRef};

use crate::lint::Severity;
use ledger::Ledger;
use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
};

pub(crate) const DEFAULT_THRESHOLD: usize = 3;

/// The `toil` settings, resolved to paths.
#[derive(Clone, Debug)]
pub(crate) struct Settings {
    pub(crate) ledger: PathBuf,
    pub(crate) table: PathBuf,
    pub(crate) threshold: usize,
    pub(crate) playbook_dir: Option<PathBuf>,
    pub(crate) spike: Severity,
}

impl Settings {
    /// From validated settings: the ledger defaults to `<backlog>/toil.toml`; other paths are
    /// relative to the project root.
    pub(crate) fn from(settings: &Value, root: &Path, backlog: &Path) -> Self {
        let toil = &settings["toil"];
        let ledger = toil["ledger"]
            .as_str()
            .map_or_else(|| backlog.join("toil.toml"), |p| root.join(p));
        Self {
            table: ledger.with_extension("md"),
            ledger,
            threshold: toil["threshold"]
                .as_u64()
                .map_or(DEFAULT_THRESHOLD, |n| n as usize),
            playbook_dir: toil["playbookDir"].as_str().map(|p| root.join(p)),
            spike: if toil["spike"] == "warning" {
                Severity::Warning
            } else {
                Severity::Error
            },
        }
    }

    pub(crate) fn ledger_name(&self) -> String {
        self.ledger
            .file_name()
            .map_or_else(|| "toil.toml".into(), |n| n.to_string_lossy().into_owned())
    }
}

/// The file system port. [`Disk`] is the real one; tests use an in-memory fake.
pub(crate) trait Files {
    fn read(&self, path: &Path) -> Result<Option<String>, String>;
    fn write(&mut self, path: &Path, text: &str) -> Result<(), String>;
    fn exists(&self, path: &Path) -> bool;
    /// Every `.md` file directly in `dir`, with its text, sorted by path.
    fn markdown_in(&self, dir: &Path) -> Result<Vec<(PathBuf, String)>, String>;
}

pub(crate) struct Disk;

impl Files for Disk {
    fn read(&self, path: &Path) -> Result<Option<String>, String> {
        match fs::read_to_string(path) {
            Ok(text) => Ok(Some(text)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    }
    fn write(&mut self, path: &Path, text: &str) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        }
        let temp = path.with_extension(format!("tmp-{}", std::process::id()));
        fs::write(&temp, text).map_err(|e| format!("{}: {e}", temp.display()))?;
        fs::rename(&temp, path).map_err(|e| {
            let _ = fs::remove_file(&temp);
            format!("{}: {e}", path.display())
        })
    }
    fn exists(&self, path: &Path) -> bool {
        path.exists()
    }
    fn markdown_in(&self, dir: &Path) -> Result<Vec<(PathBuf, String)>, String> {
        let entries = match fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(format!("{}: {e}", dir.display())),
        };
        let mut files = Vec::new();
        for entry in entries {
            let path = entry.map_err(|e| e.to_string())?.path();
            if path.is_file() && path.extension().is_some_and(|e| e == "md") {
                let text =
                    fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
                files.push((path, text));
            }
        }
        files.sort();
        Ok(files)
    }
}

/// An in-memory [`Files`] for tests.
#[cfg(test)]
#[derive(Default)]
pub(crate) struct Memory(pub(crate) std::collections::HashMap<PathBuf, String>);

#[cfg(test)]
impl Files for Memory {
    fn read(&self, path: &Path) -> Result<Option<String>, String> {
        Ok(self.0.get(path).cloned())
    }
    fn write(&mut self, path: &Path, text: &str) -> Result<(), String> {
        self.0.insert(path.to_owned(), text.to_owned());
        Ok(())
    }
    fn exists(&self, path: &Path) -> bool {
        self.0.contains_key(path)
    }
    fn markdown_in(&self, dir: &Path) -> Result<Vec<(PathBuf, String)>, String> {
        let mut files: Vec<_> = self
            .0
            .iter()
            .filter(|(p, _)| p.parent() == Some(dir) && p.extension().is_some_and(|e| e == "md"))
            .map(|(p, t)| (p.clone(), t.clone()))
            .collect();
        files.sort();
        Ok(files)
    }
}

/// The ledger, or an empty one when the file does not exist yet.
pub(crate) fn load(files: &dyn Files, settings: &Settings) -> Result<Ledger, String> {
    match files.read(&settings.ledger)? {
        None => Ok(Ledger::default()),
        Some(text) => {
            Ledger::parse(&text).map_err(|e| format!("{}: {e}", settings.ledger.display()))
        }
    }
}

pub(crate) fn render(ledger: &Ledger, settings: &Settings) -> String {
    ledger.to_markdown(&settings.ledger_name(), settings.threshold)
}

/// Writes the ledger and regenerates its table, so the two never disagree.
pub(crate) fn save(
    files: &mut dyn Files,
    settings: &Settings,
    ledger: &Ledger,
) -> Result<(), String> {
    files.write(&settings.ledger, &ledger.to_toml())?;
    files.write(&settings.table, &render(ledger, settings))
}

/// The prefilled question of a spike filed for `task`.
pub(crate) fn spike_question(task: &str) -> String {
    format!(
        "Could the routine task {task} be removed, or made a reusable utility, and should it be? \
         Ask top down: can code make it unnecessary (what), can a check make the mistake \
         impossible (must), what test proves it (prove)."
    )
}

/// The two prefilled exit criteria of a spike filed for `task`.
pub(crate) fn spike_exits(task: &str) -> [String; 2] {
    [
        format!(
            "Given the spike's findings, when the answer is yes, then an estimated story that \
             removes {task} is filed and linked with story toil set {task} --removed-by <id>"
        ),
        format!(
            "Given the spike's findings, when the answer is \"no\", then the reason is recorded \
             with story toil set {task} --no \"<reason>\""
        ),
    ]
}

/// Fails unless `task` is a row of the ledger; `story new --toil` checks before it writes.
pub(crate) fn require_row(
    files: &dyn Files,
    settings: &Settings,
    task: &str,
) -> Result<(), String> {
    let ledger = load(files, settings)?;
    if ledger.get(task).is_none() {
        return Err(format!(
            "No toil row \"{task}\" in {}. Record it first: story toil record {task} --evidence <link>",
            settings.ledger.display()
        ));
    }
    Ok(())
}

/// Writes the spike's id back to its row.
pub(crate) fn link_spike(
    files: &mut dyn Files,
    settings: &Settings,
    task: &str,
    spike: &str,
) -> Result<(), String> {
    let mut ledger = load(files, settings)?;
    let row = ledger
        .get_mut(task)
        .ok_or_else(|| format!("No toil row \"{task}\"."))?;
    row.spike = Some(spike.to_owned());
    save(files, settings, &ledger)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn settings() -> Settings {
        Settings::from(&json!({}), Path::new("/r"), Path::new("/r/backlog"))
    }

    #[test]
    fn defaults_follow_the_backlog() {
        let s = settings();
        assert_eq!(s.ledger, Path::new("/r/backlog/toil.toml"));
        assert_eq!(s.table, Path::new("/r/backlog/toil.md"));
        assert_eq!(s.threshold, 3);
        assert_eq!(s.spike, Severity::Error);
        let custom = Settings::from(
            &json!({"toil": {"ledger": "ops/toil.toml", "threshold": 5, "spike": "warning", "playbookDir": "docs/pb"}}),
            Path::new("/r"),
            Path::new("/r/backlog"),
        );
        assert_eq!(custom.ledger, Path::new("/r/ops/toil.toml"));
        assert_eq!(custom.threshold, 5);
        assert_eq!(custom.spike, Severity::Warning);
        assert_eq!(
            custom.playbook_dir.as_deref(),
            Some(Path::new("/r/docs/pb"))
        );
    }

    #[test]
    fn linking_a_spike_saves_ledger_and_table() {
        let s = settings();
        let mut files = Memory::default();
        assert!(require_row(&files, &s, "x").is_err());
        let mut ledger = Ledger::default();
        ledger
            .record(
                "x",
                None,
                ledger::Occurrence {
                    date: "2026-12-01".into(),
                    context: "a".into(),
                    evidence: "e".into(),
                },
            )
            .unwrap();
        save(&mut files, &s, &ledger).unwrap();
        require_row(&files, &s, "x").unwrap();
        link_spike(&mut files, &s, "x", "ST-9").unwrap();
        assert_eq!(
            load(&files, &s).unwrap().get("x").unwrap().spike.as_deref(),
            Some("ST-9")
        );
        assert!(files.read(&s.table).unwrap().unwrap().contains("| ST-9 |"));
    }
}
