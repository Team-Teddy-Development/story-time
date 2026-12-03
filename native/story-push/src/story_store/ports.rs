//! Ports. Each adapter (Postgres, Qdrant, Neo4j, the embedding server on the Spark) implements
//! one of these; the application layer depends only on the traits (dependency inversion), and
//! each trait is as small as its callers need (interface segregation).

use super::domain::{Expected, Link, LinkKind, OutboxEvent, Story, StoryDraft, StoryError};
use std::fmt;

/// Reads the system of record.
pub trait StoryReader {
    fn get(&self, id: &str) -> Result<Option<Story>, StoryError>;
    /// Every live story, in id order. A rebuild's input.
    fn all(&self) -> Result<Vec<Story>, StoryError>;
}

/// Writes the system of record. Each method is one transaction: the story row, its link rows
/// and one outbox row commit together or not at all.
pub trait StoryRepository: StoryReader {
    /// Allocates the next id for `prefix` inside the store (Postgres: one `UPDATE ... RETURNING`
    /// on a counter row), so two writers can never be handed the same id.
    fn next_id(&mut self, prefix: &str) -> Result<String, StoryError>;
    /// Saves `draft` if `expected` holds. Saving an explicit id moves that prefix's counter past
    /// it, so imported ids are never allocated again.
    fn save(&mut self, draft: StoryDraft, expected: Expected) -> Result<Story, StoryError>;
    /// Deletes the story if its current sha256 is `expected_sha256`; returns the delete's version.
    fn delete(&mut self, id: &str, expected_sha256: &str) -> Result<u64, StoryError>;
}

/// Reads the transactional outbox.
pub trait OutboxReader {
    /// Events with `seq > after`, in `seq` order, at most `limit`.
    fn outbox_after(&self, after: u64, limit: usize) -> Result<Vec<OutboxEvent>, StoryError>;
    /// The highest committed `seq`, or 0.
    fn outbox_head(&self) -> Result<u64, StoryError>;
}

/// Each projection's position in the outbox. Kept in Postgres beside the outbox.
pub trait Checkpoints {
    fn get(&self, projection: &str) -> u64;
    fn set(&mut self, projection: &str, seq: u64);
}

/// A projection write that failed. Always retryable: the projector holds its checkpoint.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectionError(pub String);

impl fmt::Display for ProjectionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ProjectionError {}

/// Turns text into a vector. The real adapter calls the embedding server on the Spark; the
/// model id is stored with every vector so a model change forces a rebuild, never a mix.
pub trait EmbeddingModel {
    fn model_id(&self) -> &str;
    fn dimensions(&self) -> usize;
    fn embed(&self, text: &str) -> Result<Vec<f32>, ProjectionError>;
}

/// One point in the vector projection. `version` guards against older writes.
#[derive(Clone, Debug, PartialEq)]
pub struct VectorDoc {
    pub id: String,
    pub repository: String,
    pub status: String,
    pub title: String,
    pub version: u64,
    pub model_id: String,
    pub vector: Vec<f32>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct VectorHit {
    pub id: String,
    pub score: f32,
    pub version: u64,
}

/// Qdrant. Point ids are derived from the story id, so an upsert replaces.
pub trait VectorProjection {
    /// Writes `doc` unless the stored point has a version at or above `doc.version`.
    fn upsert(&mut self, doc: VectorDoc) -> Result<(), ProjectionError>;
    /// Removes the point unless it has a version above `version`.
    fn remove(&mut self, id: &str, version: u64) -> Result<(), ProjectionError>;
    fn search(&self, vector: &[f32], limit: usize) -> Result<Vec<VectorHit>, ProjectionError>;
    fn reset(&mut self) -> Result<(), ProjectionError>;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GraphNode {
    pub id: String,
    pub repository: String,
    pub status: String,
    pub version: u64,
}

/// A story reached from a seed by following links in either direction.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Neighbor {
    pub id: String,
    pub via: LinkKind,
    pub distance: u8,
    pub version: u64,
}

/// Neo4j. A story's outgoing edges are replaced as a whole with its node.
pub trait GraphProjection {
    /// Writes the node and replaces its outgoing edges unless the stored node is at or above
    /// `node.version`. A missing target gets a placeholder node, as `story_graph` does today.
    fn upsert(&mut self, node: GraphNode, edges: &[Link]) -> Result<(), ProjectionError>;
    fn remove(&mut self, id: &str, version: u64) -> Result<(), ProjectionError>;
    /// Stories within `depth` hops of `seeds`, nearest first, seeds excluded, at most `limit`.
    fn expand(
        &self,
        seeds: &[String],
        depth: u8,
        limit: usize,
    ) -> Result<Vec<Neighbor>, ProjectionError>;
    fn reset(&mut self) -> Result<(), ProjectionError>;
}
