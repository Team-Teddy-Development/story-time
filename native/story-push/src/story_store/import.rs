//! Migration: load `backlog/*.md` into the store while both run side by side.

use super::{
    domain::{Expected, Link, StoryDraft, StoryError},
    ports::StoryRepository,
};

/// One parsed backlog file. The adapter that reads files and parses front matter reuses the
/// existing lenient parser; this type is what it hands over.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MarkdownFile {
    pub id: String,
    pub repository: String,
    pub title: String,
    pub status: String,
    pub markdown: String,
    pub links: Vec<Link>,
}

/// The sha256 of the store's markdown as of the last import of each story. Postgres: a column.
pub trait ImportLedger {
    fn last_imported(&self, id: &str) -> Option<String>;
    fn record(&mut self, id: &str, sha256: &str);
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ImportOutcome {
    Created,
    Updated,
    Unchanged,
    /// The file and the store both changed since the last import. Nothing was written.
    Diverged {
        store_sha256: String,
        file_sha256: String,
    },
}

pub struct Importer<'a> {
    repo: &'a mut dyn StoryRepository,
    ledger: &'a mut dyn ImportLedger,
}

impl<'a> Importer<'a> {
    pub fn new(repo: &'a mut dyn StoryRepository, ledger: &'a mut dyn ImportLedger) -> Self {
        Self { repo, ledger }
    }

    pub fn import(&mut self, file: MarkdownFile) -> Result<ImportOutcome, StoryError> {
        let draft = StoryDraft {
            id: file.id,
            repository: file.repository,
            title: file.title,
            status: file.status,
            markdown: file.markdown,
            links: file.links,
        };
        let file_sha = draft.sha256();
        let id = draft.id.clone();
        let Some(current) = self.repo.get(&id)? else {
            self.repo.save(draft, Expected::Absent)?;
            self.ledger.record(&id, &file_sha);
            return Ok(ImportOutcome::Created);
        };
        if current.sha256 == file_sha {
            self.ledger.record(&id, &file_sha);
            return Ok(ImportOutcome::Unchanged);
        }
        // Until cutover the store moves only through imports. A store edit since the last
        // import means two writers changed the story; a person resolves it.
        if self.ledger.last_imported(&id).as_deref() != Some(current.sha256.as_str()) {
            return Ok(ImportOutcome::Diverged {
                store_sha256: current.sha256,
                file_sha256: file_sha,
            });
        }
        self.repo.save(draft, Expected::Sha256(current.sha256))?;
        self.ledger.record(&id, &file_sha);
        Ok(ImportOutcome::Updated)
    }
}
