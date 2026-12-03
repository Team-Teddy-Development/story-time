//! ST-237 spike: Postgres as the system of record for stories, with Qdrant (vectors) and Neo4j
//! (links) as read projections fed only from a transactional outbox. These tests run the
//! application layer against the in-memory fakes; the Postgres, Qdrant, Neo4j and embedding
//! adapters implement the same ports and get contract tests of their own when they are built.

use story_time_native::story_store::{
    memory::{
        FailingGraph, HashingEmbedder, InMemoryCheckpoints, InMemoryGraph, InMemoryImportLedger,
        InMemoryStoryStore, InMemoryVectorIndex,
    },
    project, rebuild, Checkpoints, Expected, GraphProjection, GraphRagQuery, GraphSink,
    ImportOutcome, Importer, Link, LinkKind, MarkdownFile, OutboxReader, StoryCommands, StoryDraft,
    StoryError, StoryReader, StoryRepository, VectorSink,
};

fn draft(id: &str, title: &str, body: &str, links: Vec<Link>) -> StoryDraft {
    StoryDraft {
        id: id.into(),
        repository: "story-time".into(),
        title: title.into(),
        status: "ready".into(),
        markdown: format!("# {title}\n\n{body}\n"),
        links,
    }
}

fn depends_on(target: &str) -> Link {
    Link {
        kind: LinkKind::DependsOn,
        target: target.into(),
    }
}

/// A small backlog: ST-002 depends on ST-001, ST-003 relates to ST-002.
fn seeded() -> InMemoryStoryStore {
    let mut store = InMemoryStoryStore::default();
    store
        .save(
            draft(
                "ST-001",
                "Postgres story table",
                "Create the stories table and the outbox.",
                vec![],
            ),
            Expected::Absent,
        )
        .unwrap();
    store
        .save(
            draft(
                "ST-002",
                "Qdrant projection",
                "Embed each story's markdown and upsert it into Qdrant.",
                vec![depends_on("ST-001")],
            ),
            Expected::Absent,
        )
        .unwrap();
    store
        .save(
            draft(
                "ST-003",
                "Burndown chart colours",
                "Pick accessible colours for the burndown svg.",
                vec![Link {
                    kind: LinkKind::RelatesTo,
                    target: "ST-002".into(),
                }],
            ),
            Expected::Absent,
        )
        .unwrap();
    store
}

fn project_all(
    store: &InMemoryStoryStore,
    checkpoints: &mut InMemoryCheckpoints,
    vectors: &mut InMemoryVectorIndex,
    graph: &mut InMemoryGraph,
    embedder: &HashingEmbedder,
) {
    project(
        store,
        checkpoints,
        &mut VectorSink::new(vectors, embedder),
        100,
    )
    .unwrap();
    project(store, checkpoints, &mut GraphSink::new(graph), 100).unwrap();
}

// --- Write side: the repository is the only writer, and every write lands in the outbox. ---

#[test]
fn ids_come_from_the_store_and_never_collide_with_imported_stories() {
    let mut store = seeded();
    let first = store.next_id("ST").unwrap();
    let second = store.next_id("ST").unwrap();
    assert_eq!(first, "ST-004");
    assert_eq!(second, "ST-005");
    // An id allocated elsewhere (an import of ST-010) moves the counter past it.
    store
        .save(
            draft("ST-010", "Imported", "From a branch.", vec![]),
            Expected::Absent,
        )
        .unwrap();
    assert_eq!(store.next_id("ST").unwrap(), "ST-011");
}

#[test]
fn a_save_writes_the_story_and_one_outbox_event_in_one_transaction() {
    let store = seeded();
    let events = store.outbox_after(0, 10).unwrap();
    let ids: Vec<_> = events.iter().map(|e| e.story_id.as_str()).collect();
    assert_eq!(ids, ["ST-001", "ST-002", "ST-003"]);
    assert_eq!(store.get("ST-002").unwrap().unwrap().version, 1);
}

#[test]
fn a_stale_expected_sha256_is_a_conflict_and_writes_nothing() {
    let mut store = seeded();
    let before = store.get("ST-001").unwrap().unwrap();
    let head = store.outbox_head().unwrap();
    let err = store
        .save(
            draft("ST-001", "Postgres story table", "Edited.", vec![]),
            Expected::Sha256("0".repeat(64)),
        )
        .unwrap_err();
    assert_eq!(
        err,
        StoryError::Conflict {
            id: "ST-001".into(),
            current_sha256: before.sha256.clone()
        }
    );
    assert_eq!(store.get("ST-001").unwrap().unwrap(), before);
    assert_eq!(store.outbox_head().unwrap(), head);
}

#[test]
fn a_failed_commit_leaves_neither_the_story_nor_its_outbox_event() {
    let mut store = seeded();
    let head = store.outbox_head().unwrap();
    store.fail_next_commit();
    let err = store
        .save(
            draft("ST-004", "Lost", "Never committed.", vec![]),
            Expected::Absent,
        )
        .unwrap_err();
    assert!(matches!(err, StoryError::Unavailable(_)));
    assert_eq!(store.get("ST-004").unwrap(), None);
    assert_eq!(store.outbox_head().unwrap(), head);
}

#[test]
fn accept_checks_the_callers_sha256_like_the_markdown_backlog_does() {
    let mut store = seeded();
    let current = store.get("ST-001").unwrap().unwrap();
    let mut commands = StoryCommands::new(&mut store);
    assert!(matches!(
        commands.set_status("ST-001", "done", "stale"),
        Err(StoryError::Conflict { .. })
    ));
    let saved = commands
        .set_status("ST-001", "done", &current.sha256)
        .unwrap();
    assert_eq!(saved.status, "done");
    assert_eq!(saved.version, current.version + 1);
}

#[test]
fn create_allocates_the_id_inside_the_store() {
    let mut store = seeded();
    let created = StoryCommands::new(&mut store)
        .create(
            "ST",
            "story-time",
            "Neo4j projection",
            "Project links into Neo4j.",
            vec![depends_on("ST-001")],
        )
        .unwrap();
    assert_eq!(created.id, "ST-004");
    assert_eq!(created.status, "draft");
    assert!(created.markdown.contains("Project links into Neo4j."));
}

// --- Projector: outbox to Qdrant and Neo4j, idempotent and rebuildable. ---

#[test]
fn the_projector_puts_every_story_into_both_projections() {
    let store = seeded();
    let (mut checkpoints, mut vectors, mut graph) = Default::default();
    let embedder = HashingEmbedder::new(64);
    project_all(
        &store,
        &mut checkpoints,
        &mut vectors,
        &mut graph,
        &embedder,
    );

    assert_eq!(vectors.len(), 3);
    assert_eq!(vectors.version_of("ST-002"), Some(1));
    assert_eq!(
        graph.edges_from("ST-002"),
        vec![(LinkKind::DependsOn, "ST-001".to_string())]
    );
    assert_eq!(checkpoints.get("qdrant"), store.outbox_head().unwrap());
    assert_eq!(checkpoints.get("neo4j"), store.outbox_head().unwrap());
}

#[test]
fn redelivering_the_outbox_changes_nothing() {
    let store = seeded();
    let (mut checkpoints, mut vectors, mut graph) = Default::default();
    let embedder = HashingEmbedder::new(64);
    project_all(
        &store,
        &mut checkpoints,
        &mut vectors,
        &mut graph,
        &embedder,
    );
    let (v1, g1) = (vectors.clone(), graph.clone());

    // At-least-once delivery: replay everything from the start.
    let mut replay = InMemoryCheckpoints::default();
    project_all(&store, &mut replay, &mut vectors, &mut graph, &embedder);
    assert_eq!(vectors, v1);
    assert_eq!(graph, g1);
}

#[test]
fn an_older_version_never_overwrites_a_newer_one() {
    let mut vectors = InMemoryVectorIndex::default();
    let embedder = HashingEmbedder::new(64);
    let mut store = seeded();
    let v1 = store.get("ST-001").unwrap().unwrap();
    store
        .save(
            draft("ST-001", "Postgres story table", "Second edit.", vec![]),
            Expected::Sha256(v1.sha256.clone()),
        )
        .unwrap();
    let v2 = store.get("ST-001").unwrap().unwrap();

    let mut sink = VectorSink::new(&mut vectors, &embedder);
    use story_time_native::story_store::Projection;
    sink.apply(&story_time_native::story_store::Change::Upsert(v2))
        .unwrap();
    sink.apply(&story_time_native::story_store::Change::Upsert(v1))
        .unwrap();
    assert_eq!(vectors.version_of("ST-001"), Some(2));
}

#[test]
fn a_failing_projection_holds_its_checkpoint_and_converges_on_retry() {
    let store = seeded();
    let mut checkpoints = InMemoryCheckpoints::default();
    let mut graph = FailingGraph::failing_on("ST-002");

    let err = project(
        &store,
        &mut checkpoints,
        &mut GraphSink::new(&mut graph),
        100,
    )
    .unwrap_err();
    assert!(err.to_string().contains("ST-002"));
    // ST-001 landed, ST-002 did not, and the checkpoint stops before ST-002.
    assert_eq!(checkpoints.get("neo4j"), 1);
    assert!(graph.inner().has_node("ST-001"));
    assert!(!graph.inner().has_node("ST-002"));

    graph.heal();
    project(
        &store,
        &mut checkpoints,
        &mut GraphSink::new(&mut graph),
        100,
    )
    .unwrap();
    assert_eq!(checkpoints.get("neo4j"), store.outbox_head().unwrap());
    assert_eq!(
        graph.inner().edges_from("ST-002"),
        vec![(LinkKind::DependsOn, "ST-001".to_string())]
    );
}

#[test]
fn a_rebuild_from_scratch_matches_incremental_projection() {
    let mut store = seeded();
    let st3 = store.get("ST-003").unwrap().unwrap();
    store.delete("ST-003", &st3.sha256).unwrap();
    let embedder = HashingEmbedder::new(64);

    let (mut checkpoints, mut vectors, mut graph) = Default::default();
    project_all(
        &store,
        &mut checkpoints,
        &mut vectors,
        &mut graph,
        &embedder,
    );

    // A projection that lost its data, plus garbage that must not survive.
    let mut fresh_vectors = InMemoryVectorIndex::default();
    let mut fresh_graph = InMemoryGraph::default();
    fresh_graph
        .upsert(
            story_time_native::story_store::GraphNode {
                id: "ST-999".into(),
                repository: "story-time".into(),
                status: "draft".into(),
                version: 7,
            },
            &[],
        )
        .unwrap();
    let mut rebuilt = InMemoryCheckpoints::default();
    rebuild(
        &store,
        &mut rebuilt,
        &mut VectorSink::new(&mut fresh_vectors, &embedder),
    )
    .unwrap();
    rebuild(&store, &mut rebuilt, &mut GraphSink::new(&mut fresh_graph)).unwrap();

    assert_eq!(fresh_vectors, vectors);
    assert_eq!(fresh_graph, graph);
    assert!(!fresh_graph.has_node("ST-003"));
    assert_eq!(rebuilt.get("qdrant"), store.outbox_head().unwrap());
}

#[test]
fn a_delete_removes_the_story_from_both_projections() {
    let mut store = seeded();
    let embedder = HashingEmbedder::new(64);
    let (mut checkpoints, mut vectors, mut graph) = Default::default();
    project_all(
        &store,
        &mut checkpoints,
        &mut vectors,
        &mut graph,
        &embedder,
    );

    let st3 = store.get("ST-003").unwrap().unwrap();
    store.delete("ST-003", &st3.sha256).unwrap();
    project_all(
        &store,
        &mut checkpoints,
        &mut vectors,
        &mut graph,
        &embedder,
    );

    assert_eq!(vectors.version_of("ST-003"), None);
    assert!(!graph.has_node("ST-003"));
    assert_eq!(graph.edges_from("ST-003"), vec![]);
}

// --- Read side: GraphRAG = vector hits, then a graph expansion, hydrated from Postgres. ---

#[test]
fn graphrag_returns_vector_hits_then_linked_stories_with_authoritative_status() {
    let mut store = seeded();
    let embedder = HashingEmbedder::new(64);
    let (mut checkpoints, mut vectors, mut graph) = Default::default();
    project_all(
        &store,
        &mut checkpoints,
        &mut vectors,
        &mut graph,
        &embedder,
    );

    // ST-001 moves to done after projection; the answer must still say done.
    let st1 = store.get("ST-001").unwrap().unwrap();
    StoryCommands::new(&mut store)
        .set_status("ST-001", "done", &st1.sha256)
        .unwrap();

    let answer = GraphRagQuery {
        reader: &store,
        vectors: &vectors,
        graph: &graph,
        embedder: &embedder,
    }
    .search("embed markdown into qdrant", 1, 2)
    .unwrap();

    assert_eq!(answer.hits[0].id, "ST-002");
    let related: Vec<_> = answer
        .related
        .iter()
        .map(|r| (r.id.as_str(), r.status.as_str(), r.distance))
        .collect();
    assert!(related.contains(&("ST-001", "done", 1)));
    assert!(related.contains(&("ST-003", "ready", 1)));
    // The status change has not been projected yet, so the answer flags ST-001 as stale.
    assert_eq!(answer.stale, vec!["ST-001".to_string()]);
}

// --- Migration: import the Markdown backlog with hash checks while both run side by side. ---

fn file(id: &str, body: &str) -> MarkdownFile {
    MarkdownFile {
        id: id.into(),
        repository: "story-time".into(),
        title: format!("Story {id}"),
        status: "ready".into(),
        markdown: body.into(),
        links: vec![],
    }
}

#[test]
fn import_is_idempotent_and_refuses_a_file_that_diverged_from_a_store_edit() {
    let mut store = InMemoryStoryStore::default();
    let mut ledger = InMemoryImportLedger::default();

    let mut importer = Importer::new(&mut store, &mut ledger);
    assert_eq!(
        importer.import(file("ST-236", "v1")).unwrap(),
        ImportOutcome::Created
    );
    assert_eq!(
        importer.import(file("ST-236", "v1")).unwrap(),
        ImportOutcome::Unchanged
    );
    // The file changed and the store did not: the file edit is applied.
    assert_eq!(
        importer.import(file("ST-236", "v2")).unwrap(),
        ImportOutcome::Updated
    );

    // The store is edited, then the file changes too: two writers, so the import refuses.
    let current = store.get("ST-236").unwrap().unwrap();
    StoryCommands::new(&mut store)
        .set_status("ST-236", "done", &current.sha256)
        .unwrap();
    let mut importer = Importer::new(&mut store, &mut ledger);
    assert!(matches!(
        importer.import(file("ST-236", "v3")),
        Ok(ImportOutcome::Diverged { .. })
    ));
    assert_eq!(store.get("ST-236").unwrap().unwrap().status, "done");
    assert_eq!(store.next_id("ST").unwrap(), "ST-237");
}

#[test]
fn the_hashing_embedder_is_deterministic_and_normalised() {
    use story_time_native::story_store::EmbeddingModel;
    let embedder = HashingEmbedder::new(32);
    let a = embedder.embed("Qdrant projection").unwrap();
    assert_eq!(a, embedder.embed("Qdrant projection").unwrap());
    assert_eq!(a.len(), embedder.dimensions());
    let norm: f32 = a.iter().map(|x| x * x).sum::<f32>().sqrt();
    assert!((norm - 1.0).abs() < 1e-5);
}
