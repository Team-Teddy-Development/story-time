//! The GraphRAG read path.

use super::{
    domain::{LinkKind, StoryError},
    ports::{EmbeddingModel, GraphProjection, StoryReader, VectorProjection},
};

#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    pub id: String,
    pub title: String,
    pub status: String,
    pub score: f32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Related {
    pub id: String,
    pub title: String,
    pub status: String,
    pub via: LinkKind,
    pub distance: u8,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Answer {
    pub hits: Vec<Hit>,
    pub related: Vec<Related>,
    /// Stories whose projected version is behind the repository.
    pub stale: Vec<String>,
}

/// The most linked stories one answer carries, so a hub story cannot flood the context.
const RELATED_LIMIT: usize = 50;

pub struct GraphRagQuery<'a> {
    pub reader: &'a dyn StoryReader,
    pub vectors: &'a dyn VectorProjection,
    pub graph: &'a dyn GraphProjection,
    pub embedder: &'a dyn EmbeddingModel,
}

impl GraphRagQuery<'_> {
    pub fn search(&self, question: &str, k: usize, depth: u8) -> Result<Answer, StoryError> {
        let unavailable = |e: super::ports::ProjectionError| StoryError::Unavailable(e.0);
        let vector = self.embedder.embed(question).map_err(unavailable)?;
        let found = self.vectors.search(&vector, k).map_err(unavailable)?;
        let seeds: Vec<String> = found.iter().map(|h| h.id.clone()).collect();
        let neighbors = self
            .graph
            .expand(&seeds, depth, RELATED_LIMIT)
            .map_err(unavailable)?;

        let mut answer = Answer {
            hits: Vec::new(),
            related: Vec::new(),
            stale: Vec::new(),
        };
        // Hydrate from the system of record. A story the projection still has but Postgres
        // deleted is dropped; one whose version moved is returned current and flagged.
        for hit in found {
            let Some(story) = self.reader.get(&hit.id)? else {
                continue;
            };
            if story.version != hit.version {
                answer.stale.push(story.id.clone());
            }
            answer.hits.push(Hit {
                id: story.id,
                title: story.title,
                status: story.status,
                score: hit.score,
            });
        }
        for n in neighbors {
            let Some(story) = self.reader.get(&n.id)? else {
                continue;
            };
            if story.version != n.version {
                answer.stale.push(story.id.clone());
            }
            answer.related.push(Related {
                id: story.id,
                title: story.title,
                status: story.status,
                via: n.via,
                distance: n.distance,
            });
        }
        answer.stale.sort();
        answer.stale.dedup();
        Ok(answer)
    }
}
