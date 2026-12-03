//! Domain types. Nothing here knows about a database.

use std::fmt;

/// How a story points at another story. The same three kinds the Markdown front matter carries.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum LinkKind {
    DependsOn,
    RelatesTo,
    InEpic,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Link {
    pub kind: LinkKind,
    pub target: String,
}

/// What a caller asks the repository to store. `markdown` is the whole story document, the same
/// text a `backlog/ST-###.md` file holds today; `title`, `status` and `links` are its indexed
/// columns.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoryDraft {
    pub id: String,
    pub repository: String,
    pub title: String,
    pub status: String,
    pub markdown: String,
    pub links: Vec<Link>,
}

impl StoryDraft {
    /// The story as one document: front matter, then the body. This is what a Markdown export
    /// writes, so the hash of a stored story equals the hash of its exported file.
    pub fn canonical(&self) -> String {
        let mut links = self.links.clone();
        links.sort();
        let list = |kind: LinkKind| {
            links
                .iter()
                .filter(|l| l.kind == kind)
                .map(|l| l.target.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        };
        let epic = list(LinkKind::InEpic);
        format!(
            "---\nid: {}\nrepository: {}\ntitle: {:?}\nstatus: {}\n{}depends_on: [{}]\nrelates_to: [{}]\n---\n\n{}",
            self.id,
            self.repository,
            self.title,
            self.status,
            if epic.is_empty() { String::new() } else { format!("epic: {epic}\n") },
            list(LinkKind::DependsOn),
            list(LinkKind::RelatesTo),
            self.markdown
        )
    }

    pub fn sha256(&self) -> String {
        sha256_hex(&self.canonical())
    }
}

/// A stored story. `version` rises by one on every committed write and orders projection
/// writes. `sha256` is over [`StoryDraft::canonical`] (front matter included, so a status change
/// changes it) and is the optimistic-concurrency token callers send back as `expected_sha256`,
/// unchanged from the Markdown backlog's MCP contract.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Story {
    pub id: String,
    pub repository: String,
    pub title: String,
    pub status: String,
    pub markdown: String,
    pub links: Vec<Link>,
    pub version: u64,
    pub sha256: String,
}

impl Story {
    pub fn draft(&self) -> StoryDraft {
        StoryDraft {
            id: self.id.clone(),
            repository: self.repository.clone(),
            title: self.title.clone(),
            status: self.status.clone(),
            markdown: self.markdown.clone(),
            links: self.links.clone(),
        }
    }

    /// The Markdown export of this story.
    pub fn to_markdown(&self) -> String {
        self.draft().canonical()
    }
}

/// The write precondition, the same one `story_set` and `story_accept` take.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Expected {
    /// The story must not exist yet.
    Absent,
    /// The story's current `sha256` must equal this.
    Sha256(String),
}

/// One row of the transactional outbox. It names the story and the version the write produced;
/// it does not carry the story, so a consumer always reads the current state and a late event
/// can never resurrect old content.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutboxEvent {
    pub seq: u64,
    pub story_id: String,
    pub version: u64,
}

/// What a projection is asked to do for one story.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    Upsert(Story),
    /// The story is gone. `version` is the version of the delete, so an older upsert that
    /// arrives later is ignored.
    Remove {
        id: String,
        version: u64,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StoryError {
    /// `expected_sha256` did not match; nothing was written.
    Conflict {
        id: String,
        current_sha256: String,
    },
    NotFound(String),
    Invalid(String),
    /// The store refused or lost the transaction; nothing was written. Retryable.
    Unavailable(String),
}

impl fmt::Display for StoryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Conflict { id, current_sha256 } => {
                write!(f, "{id} changed; current sha256 {current_sha256}")
            }
            Self::NotFound(id) => write!(f, "{id} not found"),
            Self::Invalid(m) => write!(f, "invalid: {m}"),
            Self::Unavailable(m) => write!(f, "store unavailable: {m}"),
        }
    }
}

impl std::error::Error for StoryError {}

pub fn sha256_hex(text: &str) -> String {
    ring::digest::digest(&ring::digest::SHA256, text.as_bytes())
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
