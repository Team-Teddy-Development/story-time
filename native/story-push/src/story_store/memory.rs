//! In-memory fakes for every port. Used by the tests and as the reference behaviour the real
//! adapters' contract tests compare against.

use super::{
    domain::{Expected, Link, LinkKind, OutboxEvent, Story, StoryDraft, StoryError},
    import::ImportLedger,
    ports::{
        Checkpoints, EmbeddingModel, GraphNode, GraphProjection, Neighbor, OutboxReader,
        ProjectionError, StoryReader, StoryRepository, VectorDoc, VectorHit, VectorProjection,
    },
};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

/// The Postgres fake. Each write method stages its changes and commits them together, which is
/// what one Postgres transaction over `stories`, `story_links`, `outbox` and `id_counters` does.
#[derive(Default)]
pub struct InMemoryStoryStore {
    stories: BTreeMap<String, Story>,
    /// Versions survive a delete, so a re-created id keeps counting up.
    versions: BTreeMap<String, u64>,
    outbox: Vec<OutboxEvent>,
    counters: BTreeMap<String, u64>,
    fail_next: bool,
}

impl InMemoryStoryStore {
    /// The next commit fails as if Postgres aborted the transaction.
    pub fn fail_next_commit(&mut self) {
        self.fail_next = true;
    }

    fn check(&self, id: &str, expected: &Expected) -> Result<(), StoryError> {
        match (self.stories.get(id), expected) {
            (None, Expected::Absent) => Ok(()),
            (Some(s), Expected::Sha256(sha)) if &s.sha256 == sha => Ok(()),
            (None, Expected::Sha256(_)) => Err(StoryError::NotFound(id.into())),
            (Some(s), _) => Err(StoryError::Conflict {
                id: id.into(),
                current_sha256: s.sha256.clone(),
            }),
        }
    }

    fn commit(&mut self, id: &str, version: u64, story: Option<Story>) -> Result<(), StoryError> {
        if std::mem::take(&mut self.fail_next) {
            return Err(StoryError::Unavailable("transaction aborted".into()));
        }
        if let Some((prefix, n)) = split_id(id) {
            let counter = self.counters.entry(prefix.into()).or_default();
            *counter = (*counter).max(n);
        }
        match story {
            Some(story) => self.stories.insert(id.into(), story),
            None => self.stories.remove(id),
        };
        self.versions.insert(id.into(), version);
        let seq = self.outbox.len() as u64 + 1;
        self.outbox.push(OutboxEvent {
            seq,
            story_id: id.into(),
            version,
        });
        Ok(())
    }
}

fn split_id(id: &str) -> Option<(&str, u64)> {
    let (prefix, digits) = id.rsplit_once('-')?;
    Some((prefix, digits.parse().ok()?))
}

impl StoryReader for InMemoryStoryStore {
    fn get(&self, id: &str) -> Result<Option<Story>, StoryError> {
        Ok(self.stories.get(id).cloned())
    }
    fn all(&self) -> Result<Vec<Story>, StoryError> {
        Ok(self.stories.values().cloned().collect())
    }
}

impl StoryRepository for InMemoryStoryStore {
    fn next_id(&mut self, prefix: &str) -> Result<String, StoryError> {
        let counter = self.counters.entry(prefix.into()).or_default();
        *counter += 1;
        Ok(format!("{prefix}-{:03}", *counter))
    }

    fn save(&mut self, draft: StoryDraft, expected: Expected) -> Result<Story, StoryError> {
        if split_id(&draft.id).is_none() {
            return Err(StoryError::Invalid(format!("bad id {}", draft.id)));
        }
        self.check(&draft.id, &expected)?;
        let version = self.versions.get(&draft.id).copied().unwrap_or(0) + 1;
        let story = Story {
            sha256: draft.sha256(),
            id: draft.id,
            repository: draft.repository,
            title: draft.title,
            status: draft.status,
            markdown: draft.markdown,
            links: draft.links,
            version,
        };
        let id = story.id.clone();
        self.commit(&id, version, Some(story.clone()))?;
        Ok(story)
    }

    fn delete(&mut self, id: &str, expected_sha256: &str) -> Result<u64, StoryError> {
        self.check(id, &Expected::Sha256(expected_sha256.into()))?;
        let version = self.versions.get(id).copied().unwrap_or(0) + 1;
        self.commit(id, version, None)?;
        Ok(version)
    }
}

impl OutboxReader for InMemoryStoryStore {
    fn outbox_after(&self, after: u64, limit: usize) -> Result<Vec<OutboxEvent>, StoryError> {
        Ok(self
            .outbox
            .iter()
            .filter(|e| e.seq > after)
            .take(limit)
            .cloned()
            .collect())
    }
    fn outbox_head(&self) -> Result<u64, StoryError> {
        Ok(self.outbox.last().map_or(0, |e| e.seq))
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InMemoryCheckpoints(BTreeMap<String, u64>);

impl Checkpoints for InMemoryCheckpoints {
    fn get(&self, projection: &str) -> u64 {
        self.0.get(projection).copied().unwrap_or(0)
    }
    fn set(&mut self, projection: &str, seq: u64) {
        self.0.insert(projection.into(), seq);
    }
}

#[derive(Default)]
pub struct InMemoryImportLedger(BTreeMap<String, String>);

impl ImportLedger for InMemoryImportLedger {
    fn last_imported(&self, id: &str) -> Option<String> {
        self.0.get(id).cloned()
    }
    fn record(&mut self, id: &str, sha256: &str) {
        self.0.insert(id.into(), sha256.into());
    }
}

/// A deterministic bag-of-words embedder: each lower-cased word adds one to a hashed bucket,
/// then the vector is L2-normalised. Similar wording gives similar vectors, which is all the
/// tests need from a model.
pub struct HashingEmbedder {
    dimensions: usize,
}

impl HashingEmbedder {
    pub fn new(dimensions: usize) -> Self {
        Self { dimensions }
    }
}

impl EmbeddingModel for HashingEmbedder {
    fn model_id(&self) -> &str {
        "fake/hashing-bow"
    }
    fn dimensions(&self) -> usize {
        self.dimensions
    }
    fn embed(&self, text: &str) -> Result<Vec<f32>, ProjectionError> {
        let mut v = vec![0f32; self.dimensions];
        for word in text
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| w.len() > 2)
        {
            // FNV-1a, so the bucket does not depend on the process's hasher seed.
            let hash = word
                .to_lowercase()
                .bytes()
                .fold(0xcbf2_9ce4_8422_2325u64, |h, b| {
                    (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
                });
            v[(hash % self.dimensions as u64) as usize] += 1.0;
        }
        let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt();
        if norm > 0.0 {
            v.iter_mut().for_each(|x| *x /= norm);
        }
        Ok(v)
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct InMemoryVectorIndex {
    points: BTreeMap<String, VectorDoc>,
}

impl InMemoryVectorIndex {
    pub fn len(&self) -> usize {
        self.points.len()
    }
    pub fn is_empty(&self) -> bool {
        self.points.is_empty()
    }
    pub fn version_of(&self, id: &str) -> Option<u64> {
        self.points.get(id).map(|p| p.version)
    }
}

impl VectorProjection for InMemoryVectorIndex {
    fn upsert(&mut self, doc: VectorDoc) -> Result<(), ProjectionError> {
        if self.version_of(&doc.id).is_some_and(|v| v >= doc.version) {
            return Ok(());
        }
        self.points.insert(doc.id.clone(), doc);
        Ok(())
    }
    fn remove(&mut self, id: &str, version: u64) -> Result<(), ProjectionError> {
        if self.version_of(id).is_some_and(|v| v <= version) {
            self.points.remove(id);
        }
        Ok(())
    }
    fn search(&self, vector: &[f32], limit: usize) -> Result<Vec<VectorHit>, ProjectionError> {
        let mut hits: Vec<_> = self
            .points
            .values()
            .map(|p| VectorHit {
                id: p.id.clone(),
                score: p.vector.iter().zip(vector).map(|(a, b)| a * b).sum(),
                version: p.version,
            })
            .collect();
        hits.sort_by(|a, b| b.score.total_cmp(&a.score).then_with(|| a.id.cmp(&b.id)));
        hits.truncate(limit);
        Ok(hits)
    }
    fn reset(&mut self) -> Result<(), ProjectionError> {
        self.points.clear();
        Ok(())
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InMemoryGraph {
    nodes: BTreeMap<String, GraphNode>,
    edges: BTreeMap<String, Vec<(LinkKind, String)>>,
}

impl InMemoryGraph {
    pub fn has_node(&self, id: &str) -> bool {
        self.nodes.contains_key(id)
    }
    pub fn edges_from(&self, id: &str) -> Vec<(LinkKind, String)> {
        self.edges.get(id).cloned().unwrap_or_default()
    }
}

impl GraphProjection for InMemoryGraph {
    fn upsert(&mut self, node: GraphNode, edges: &[Link]) -> Result<(), ProjectionError> {
        if self
            .nodes
            .get(&node.id)
            .is_some_and(|n| n.version >= node.version)
        {
            return Ok(());
        }
        let mut out: Vec<_> = edges.iter().map(|l| (l.kind, l.target.clone())).collect();
        out.sort();
        if out.is_empty() {
            self.edges.remove(&node.id);
        } else {
            self.edges.insert(node.id.clone(), out);
        }
        self.nodes.insert(node.id.clone(), node);
        Ok(())
    }
    fn remove(&mut self, id: &str, version: u64) -> Result<(), ProjectionError> {
        if self.nodes.get(id).is_some_and(|n| n.version <= version) {
            self.nodes.remove(id);
            self.edges.remove(id);
        }
        Ok(())
    }
    fn expand(
        &self,
        seeds: &[String],
        depth: u8,
        limit: usize,
    ) -> Result<Vec<Neighbor>, ProjectionError> {
        // Breadth first over edges in both directions: Cypher's `-[*1..depth]-`.
        let mut seen: BTreeSet<String> = seeds.iter().cloned().collect();
        let mut queue: VecDeque<(String, u8)> = seeds.iter().map(|s| (s.clone(), 0)).collect();
        let mut found = Vec::new();
        while let Some((id, d)) = queue.pop_front() {
            if d == depth {
                continue;
            }
            let outgoing = self.edges_from(&id);
            let incoming = self
                .edges
                .iter()
                .flat_map(|(from, out)| out.iter().map(move |(k, to)| (from, *k, to)))
                .filter(|(_, _, to)| **to == id)
                .map(|(from, k, _)| (k, from.clone()));
            for (kind, next) in outgoing.into_iter().chain(incoming) {
                if seen.insert(next.clone()) {
                    let version = self.nodes.get(&next).map_or(0, |n| n.version);
                    found.push(Neighbor {
                        id: next.clone(),
                        via: kind,
                        distance: d + 1,
                        version,
                    });
                    queue.push_back((next, d + 1));
                }
            }
        }
        found.truncate(limit);
        Ok(found)
    }
    fn reset(&mut self) -> Result<(), ProjectionError> {
        self.nodes.clear();
        self.edges.clear();
        Ok(())
    }
}

/// A graph that refuses writes for one story until healed: a Neo4j outage mid-batch.
pub struct FailingGraph {
    inner: InMemoryGraph,
    failing: Option<String>,
}

impl FailingGraph {
    pub fn failing_on(id: &str) -> Self {
        Self {
            inner: InMemoryGraph::default(),
            failing: Some(id.into()),
        }
    }
    pub fn heal(&mut self) {
        self.failing = None;
    }
    pub fn inner(&self) -> &InMemoryGraph {
        &self.inner
    }
}

impl GraphProjection for FailingGraph {
    fn upsert(&mut self, node: GraphNode, edges: &[Link]) -> Result<(), ProjectionError> {
        if self.failing.as_deref() == Some(node.id.as_str()) {
            return Err(ProjectionError(format!(
                "neo4j unavailable writing {}",
                node.id
            )));
        }
        self.inner.upsert(node, edges)
    }
    fn remove(&mut self, id: &str, version: u64) -> Result<(), ProjectionError> {
        self.inner.remove(id, version)
    }
    fn expand(
        &self,
        seeds: &[String],
        depth: u8,
        limit: usize,
    ) -> Result<Vec<Neighbor>, ProjectionError> {
        self.inner.expand(seeds, depth, limit)
    }
    fn reset(&mut self) -> Result<(), ProjectionError> {
        self.inner.reset()
    }
}
