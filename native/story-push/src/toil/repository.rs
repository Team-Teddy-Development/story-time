//! The ledger port and its adapters. A save writes the ledger and the table rendered from it,
//! so the table never lags the ledger it is generated from.

use super::{codec, ledger::Ledger, render, rules::Playbook, settings::ToilSettings};
#[cfg(test)]
use std::cell::{Cell, RefCell};
use std::{
    fs,
    path::{Path, PathBuf},
};

pub(crate) trait LedgerRepository {
    /// The ledger, or `None` when no ledger file exists yet.
    fn load(&self) -> Result<Option<Ledger>, String>;
    /// Writes the ledger and its rendered table.
    fn save(&self, ledger: &Ledger) -> Result<(), String>;
}

/// The ledger and table files under the project root, at the paths of [`ToilSettings`].
pub(crate) struct FileLedgerRepository {
    pub(crate) root: PathBuf,
    pub(crate) settings: ToilSettings,
}

impl FileLedgerRepository {
    pub(crate) fn ledger_path(&self) -> PathBuf {
        self.root.join(&self.settings.ledger)
    }
    pub(crate) fn table_path(&self) -> PathBuf {
        self.root.join(&self.settings.table)
    }
}

impl LedgerRepository for FileLedgerRepository {
    fn load(&self) -> Result<Option<Ledger>, String> {
        let path = self.ledger_path();
        match fs::read_to_string(&path) {
            Ok(text) => codec::decode(&text)
                .map(Some)
                .map_err(|e| format!("{}: {e}", self.settings.ledger)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("Could not read {}: {e}", self.settings.ledger)),
        }
    }

    /// Writes both files through temporary siblings. The table is renamed into place first;
    /// if the ledger rename then fails, the previous table is put back, so the two files
    /// never disagree.
    fn save(&self, ledger: &Ledger) -> Result<(), String> {
        let (ledger_path, table_path) = (self.ledger_path(), self.table_path());
        let previous_table = fs::read(&table_path).ok();
        let table = staged(&table_path, &render::table(ledger))?;
        let text = staged(&ledger_path, &codec::encode(ledger))?;
        let write = |from: &Path, to: &Path| {
            fs::rename(from, to).map_err(|e| format!("Could not write {}: {e}", to.display()))
        };
        if let Err(e) = write(&table, &table_path) {
            let _ = fs::remove_file(&text);
            return Err(e);
        }
        if let Err(e) = write(&text, &ledger_path) {
            match previous_table {
                Some(bytes) => {
                    let _ = fs::write(&table_path, bytes);
                }
                None => {
                    let _ = fs::remove_file(&table_path);
                }
            }
            let _ = fs::remove_file(&text);
            return Err(e);
        }
        Ok(())
    }
}

/// Writes `text` beside `path` under a temporary name, creating the directory.
fn staged(path: &Path, text: &str) -> Result<PathBuf, String> {
    let parent = path.parent().ok_or("A toil path needs a directory.")?;
    fs::create_dir_all(parent)
        .map_err(|e| format!("Could not create {}: {e}", parent.display()))?;
    let name = path.file_name().ok_or("A toil path needs a file name.")?;
    let temp = parent.join(format!(
        ".{}.{}.tmp",
        name.to_string_lossy(),
        std::process::id()
    ));
    fs::write(&temp, text).map_err(|e| format!("Could not write {}: {e}", temp.display()))?;
    Ok(temp)
}

#[cfg(test)]
/// An in-memory ledger for tests. `fail_saves` makes every save fail, to drive compensation.
#[derive(Default)]
pub(crate) struct InMemoryLedgerRepository {
    pub(crate) ledger: RefCell<Option<Ledger>>,
    pub(crate) saves: Cell<usize>,
    pub(crate) fail_saves: Cell<bool>,
}

#[cfg(test)]
impl InMemoryLedgerRepository {
    pub(crate) fn with(ledger: Ledger) -> Self {
        let repo = Self::default();
        *repo.ledger.borrow_mut() = Some(ledger);
        repo
    }
}

#[cfg(test)]
impl LedgerRepository for InMemoryLedgerRepository {
    fn load(&self) -> Result<Option<Ledger>, String> {
        Ok(self.ledger.borrow().clone())
    }
    fn save(&self, ledger: &Ledger) -> Result<(), String> {
        if self.fail_saves.get() {
            return Err("disk full".into());
        }
        self.saves.set(self.saves.get() + 1);
        *self.ledger.borrow_mut() = Some(ledger.clone());
        Ok(())
    }
}

/// The markdown files directly in the playbook directory, by path relative to `root`.
/// Nested folders are walked too, and the paths come back sorted.
pub(crate) fn playbooks(root: &Path, dir: &str) -> Result<Vec<Playbook>, String> {
    let mut found = Vec::new();
    walk(root, &root.join(dir), &mut found)?;
    found.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(found)
}

fn walk(root: &Path, dir: &Path, found: &mut Vec<Playbook>) -> Result<(), String> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(format!("Could not list {}: {e}", dir.display())),
    };
    for entry in entries {
        let path = entry.map_err(|e| e.to_string())?.path();
        if path.is_dir() {
            walk(root, &path, found)?;
        } else if path.extension().is_some_and(|e| e == "md") {
            let text = fs::read_to_string(&path)
                .map_err(|e| format!("Could not read {}: {e}", path.display()))?;
            let relative = path.strip_prefix(root).unwrap_or(&path);
            let parts: Vec<String> = relative
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect();
            found.push(Playbook {
                path: parts.join("/"),
                text,
            });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{lint::Severity, toil::ledger::Occurrence};

    fn temp_root(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("toil-repo-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        root
    }

    fn repo(root: &Path) -> FileLedgerRepository {
        FileLedgerRepository {
            root: root.to_owned(),
            settings: ToilSettings {
                threshold: 3,
                ledger: "backlog/toil.toml".into(),
                table: "backlog/toil.md".into(),
                playbooks: "docs/playbooks".into(),
                spike_severity: Severity::Error,
            },
        }
    }

    #[test]
    fn a_missing_ledger_file_loads_as_none() {
        let root = temp_root("missing");
        assert_eq!(repo(&root).load(), Ok(None));
    }

    #[test]
    fn a_save_writes_the_ledger_and_its_table_and_loads_back() {
        let root = temp_root("save");
        let mut ledger = Ledger::default();
        ledger
            .record(
                "renumber-ids",
                None,
                Occurrence {
                    date: "2026-12-03".into(),
                    context: "x".into(),
                    evidence: "https://example.com".into(),
                },
            )
            .unwrap();
        let repo = repo(&root);
        repo.save(&ledger).unwrap();
        assert_eq!(repo.load(), Ok(Some(ledger.clone())));
        assert_eq!(
            fs::read_to_string(root.join("backlog/toil.md")).unwrap(),
            render::table(&ledger)
        );
        assert_eq!(
            fs::read_to_string(root.join("backlog/toil.toml")).unwrap(),
            codec::encode(&ledger)
        );
    }

    #[test]
    fn a_malformed_ledger_names_its_file() {
        let root = temp_root("malformed");
        fs::create_dir_all(root.join("backlog")).unwrap();
        fs::write(root.join("backlog/toil.toml"), "[[task]]\nid = 3\n").unwrap();
        let error = repo(&root).load().unwrap_err();
        assert!(
            error.contains("backlog/toil.toml") && error.contains("id"),
            "{error}"
        );
    }

    #[test]
    fn playbooks_are_the_markdown_files_of_the_directory() {
        let root = temp_root("playbooks");
        fs::create_dir_all(root.join("docs/playbooks/nested")).unwrap();
        fs::write(root.join("docs/playbooks/b.md"), "B").unwrap();
        fs::write(root.join("docs/playbooks/a.md"), "A").unwrap();
        fs::write(root.join("docs/playbooks/notes.txt"), "no").unwrap();
        fs::write(root.join("docs/playbooks/nested/c.md"), "C").unwrap();
        let found = playbooks(&root, "docs/playbooks").unwrap();
        let paths: Vec<&str> = found.iter().map(|p| p.path.as_str()).collect();
        assert_eq!(
            paths,
            [
                "docs/playbooks/a.md",
                "docs/playbooks/b.md",
                "docs/playbooks/nested/c.md"
            ]
        );
        assert_eq!(found[0].text, "A");
        assert_eq!(playbooks(&root, "docs/none").unwrap(), []);
    }
}
