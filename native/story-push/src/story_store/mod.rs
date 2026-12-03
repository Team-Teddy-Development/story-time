//! ST-237 spike prototype: stories stored in Postgres, with Qdrant and Neo4j as read projections.
//!
//! Not wired into any command. It proves the shape of the design in
//! `docs/adr/0009-postgres-story-store.md` against in-memory fakes:
//!
//! - **System of record.** [`StoryRepository`] is the only writer. One save writes the story, its
//!   links and one [`OutboxEvent`] in one transaction, and checks the caller's `expected_sha256`
//!   exactly as the Markdown backlog's write tools do today.
//! - **Projections.** Qdrant ([`VectorProjection`]) and Neo4j ([`GraphProjection`]) are never
//!   written by a command. [`project`] reads the outbox after a per-projection checkpoint, and
//!   [`rebuild`] recreates a projection from the repository alone. Every projection write is an
//!   idempotent upsert guarded by the story's version, so redelivery and reordering converge.
//! - **Read side.** [`GraphRagQuery`] embeds the question, takes the nearest stories from the
//!   vector projection, expands their links in the graph projection, and hydrates every result
//!   from the repository, so a status is never older than Postgres.
//! - **Migration.** [`Importer`] loads the Markdown backlog with a per-file hash ledger, so the two
//!   can run side by side until cutover and a file that diverged from a store edit is refused.

mod commands;
mod domain;
mod import;
pub mod memory;
mod ports;
mod projector;
mod query;

pub use commands::StoryCommands;
pub use domain::{
    sha256_hex, Change, Expected, Link, LinkKind, OutboxEvent, Story, StoryDraft, StoryError,
};
pub use import::{ImportLedger, ImportOutcome, Importer, MarkdownFile};
pub use ports::{
    Checkpoints, EmbeddingModel, GraphNode, GraphProjection, Neighbor, OutboxReader,
    ProjectionError, StoryReader, StoryRepository, VectorDoc, VectorHit, VectorProjection,
};
pub use projector::{project, rebuild, GraphSink, Projection, VectorSink};
pub use query::{Answer, GraphRagQuery, Hit, Related};
