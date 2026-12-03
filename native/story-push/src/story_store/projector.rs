//! The outbox consumer. One worker per projection, each with its own checkpoint, so a Qdrant
//! outage never stalls Neo4j and the other way round.

use super::{
    domain::{Change, StoryError},
    ports::{
        Checkpoints, EmbeddingModel, GraphNode, GraphProjection, OutboxReader, ProjectionError,
        StoryReader, VectorDoc, VectorProjection,
    },
};

/// A destination the projector can drive. Adapters wrap the ports.
pub trait Projection {
    /// The checkpoint name.
    fn name(&self) -> &str;
    fn apply(&mut self, change: &Change) -> Result<(), ProjectionError>;
    fn reset(&mut self) -> Result<(), ProjectionError>;
}

pub struct VectorSink<'a> {
    index: &'a mut dyn VectorProjection,
    embedder: &'a dyn EmbeddingModel,
}

impl<'a> VectorSink<'a> {
    pub fn new(index: &'a mut dyn VectorProjection, embedder: &'a dyn EmbeddingModel) -> Self {
        Self { index, embedder }
    }
}

impl Projection for VectorSink<'_> {
    fn name(&self) -> &str {
        "qdrant"
    }
    fn apply(&mut self, change: &Change) -> Result<(), ProjectionError> {
        match change {
            Change::Upsert(story) => {
                let vector = self
                    .embedder
                    .embed(&format!("{}\n\n{}", story.title, story.markdown))?;
                self.index.upsert(VectorDoc {
                    id: story.id.clone(),
                    repository: story.repository.clone(),
                    status: story.status.clone(),
                    title: story.title.clone(),
                    version: story.version,
                    model_id: self.embedder.model_id().into(),
                    vector,
                })
            }
            Change::Remove { id, version } => self.index.remove(id, *version),
        }
    }
    fn reset(&mut self) -> Result<(), ProjectionError> {
        self.index.reset()
    }
}

pub struct GraphSink<'a> {
    graph: &'a mut dyn GraphProjection,
}

impl<'a> GraphSink<'a> {
    pub fn new(graph: &'a mut dyn GraphProjection) -> Self {
        Self { graph }
    }
}

impl Projection for GraphSink<'_> {
    fn name(&self) -> &str {
        "neo4j"
    }
    fn apply(&mut self, change: &Change) -> Result<(), ProjectionError> {
        match change {
            Change::Upsert(story) => self.graph.upsert(
                GraphNode {
                    id: story.id.clone(),
                    repository: story.repository.clone(),
                    status: story.status.clone(),
                    version: story.version,
                },
                &story.links,
            ),
            Change::Remove { id, version } => self.graph.remove(id, *version),
        }
    }
    fn reset(&mut self) -> Result<(), ProjectionError> {
        self.graph.reset()
    }
}

/// Applies outbox events after the projection's checkpoint, at most `batch`, and returns the
/// new checkpoint. Each event is resolved against the repository's current state, so a replayed
/// or late event writes the newest version (or a removal), never the content it was raised for.
/// The checkpoint moves after each applied event; a failure stops the run with the checkpoint
/// on the last success, and the next run retries from there (at-least-once, idempotent writes).
pub fn project<S: StoryReader + OutboxReader>(
    source: &S,
    checkpoints: &mut dyn Checkpoints,
    sink: &mut dyn Projection,
    batch: usize,
) -> Result<u64, ProjectionError> {
    let name = sink.name().to_owned();
    let mut cursor = checkpoints.get(&name);
    for event in source.outbox_after(cursor, batch).map_err(store)? {
        let change = match source.get(&event.story_id).map_err(store)? {
            Some(story) => Change::Upsert(story),
            None => Change::Remove {
                id: event.story_id.clone(),
                version: event.version,
            },
        };
        sink.apply(&change).map_err(|e| {
            ProjectionError(format!(
                "{name}: {} at seq {}: {e}",
                event.story_id, event.seq
            ))
        })?;
        cursor = event.seq;
        checkpoints.set(&name, cursor);
    }
    Ok(cursor)
}

fn store(e: StoryError) -> ProjectionError {
    ProjectionError(e.to_string())
}

/// Recreates the projection from the repository alone.
pub fn rebuild<S: StoryReader + OutboxReader>(
    source: &S,
    checkpoints: &mut dyn Checkpoints,
    sink: &mut dyn Projection,
) -> Result<u64, ProjectionError> {
    // Read the head first: events committed while the rebuild runs are replayed afterwards,
    // which the version guard makes harmless.
    let head = source.outbox_head().map_err(store)?;
    sink.reset()?;
    for story in source.all().map_err(store)? {
        sink.apply(&Change::Upsert(story))?;
    }
    checkpoints.set(sink.name(), head);
    Ok(head)
}
