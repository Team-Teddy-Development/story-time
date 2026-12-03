# ST-237 spike: Postgres story store with Qdrant and Neo4j GraphRAG projections

Question: can the backlog move from one committed `backlog/*.md` file per story to Postgres as the system of record, with Qdrant (embeddings of each story) and Neo4j (links) as read projections, so that a story change stops costing a commit, a PR and a CI run? What are the ports, the consistency rule, and the migration path?

Answer: **yes.** Postgres holds everything authoritative, including the whole Markdown document and the links. Qdrant and Neo4j are fed only from a transactional outbox by an idempotent, version-guarded projector, and either can be rebuilt from Postgres alone. The write contract (`expected_sha256`) does not change. The prototype in `native/story-push/src/story_store/` proves the shape against in-memory fakes: `tests/story_store.rs`, red 0/15, then green 15/15. The decision is [ADR 0009](../adr/0009-postgres-story-store.md), proposed.

## Why the files jam CI

- A hosted write is a `story-time/<ID>` branch and a PR (ST-133). Each PR runs `test`, `Native Gitea Rust`, `story-link` and `story-ids`; each merge runs `story-sync`, serialized by its concurrency group.
- Since 2026-11-26, 47 of 52 commits on `main` touched `backlog/`. 46 `story-time/*` branches exist on the remote. The Actions log for the same window: 38 `Native Gitea Rust`, 24 `test`, 14 `story-link`, 13 `story-ids`, 11 `story-sync` runs.
- IDs are allocated by scanning every branch (`next_id.rs`), which races when two writers allocate before either pushes; ST-133's create retries once on a push conflict.

## The three stores

| Store | Holds | Authority | If lost |
| --- | --- | --- | --- |
| Postgres | stories (fields, whole Markdown, `version`, `sha256`), links, outbox, checkpoints, ID counters, import ledger | System of record | Restore from backup |
| Qdrant | one point per story: embedding of title + Markdown; payload id, repository, status, title, version, model id | Projection | `rebuild --projection qdrant` |
| Neo4j | `Story`/`Epic` nodes, `DEPENDS_ON`, `RELATES_TO`, `IN_EPIC` (existing schema) | Projection | `rebuild --projection neo4j` |

Writing to Qdrant or Neo4j directly is not allowed. The outbox is the only path.

### Postgres schema (sketch)

```sql
CREATE TABLE stories (
  id          text PRIMARY KEY,            -- 'ST-237'
  repository  text NOT NULL,               -- registry key
  title       text NOT NULL,
  status      text NOT NULL,
  type        text, size int, epic text,
  markdown    text NOT NULL,               -- the whole story body
  version     bigint NOT NULL,             -- +1 on every write, orders projection writes
  sha256      char(64) NOT NULL,           -- over the canonical export; the expected_sha256 token
  import_sha256 char(64),                  -- migration ledger: hash at the last file import
  updated_at  timestamptz NOT NULL DEFAULT now()
);
CREATE TABLE story_links (
  from_id text REFERENCES stories ON DELETE CASCADE,
  kind    text CHECK (kind IN ('depends_on','relates_to','in_epic')),
  to_id   text NOT NULL,                   -- no FK: may name another repository's story
  PRIMARY KEY (from_id, kind, to_id)
);
CREATE TABLE outbox (
  seq       bigserial PRIMARY KEY,
  story_id  text NOT NULL,
  version   bigint NOT NULL,
  created_at timestamptz NOT NULL DEFAULT now()
);
CREATE TABLE projection_checkpoints (name text PRIMARY KEY, seq bigint NOT NULL);
CREATE TABLE id_counters (prefix text PRIMARY KEY, last int NOT NULL);
-- Allocate: UPDATE id_counters SET last = last + 1 WHERE prefix = $1 RETURNING last;
-- Explicit id: INSERT ... ON CONFLICT (prefix) DO UPDATE SET last = greatest(id_counters.last, $2);
```

A write is `BEGIN; check sha256; upsert stories; replace story_links; insert outbox; COMMIT`. The projector runs as a Temporal workflow in Rust on the coffee cluster (owner, 2026-12-03): one long-running workflow per projection with a fixed workflow id (`story-projection-qdrant`, `story-projection-neo4j`), so Temporal guarantees one projector each; reading the outbox, embedding and upserting are idempotent activities; the checkpoint stays in Postgres. ST-239 owns this and deterministic ingestion. The worker needs tokio, so it is its own crate beside the synchronous `story` binary.

## Ports (the prototype's public surface)

| Port | Responsibility | Fake | Real adapter |
| --- | --- | --- | --- |
| `StoryReader` | `get`, `all` | `InMemoryStoryStore` | Postgres |
| `StoryRepository: StoryReader` | `next_id`, `save(draft, Expected)`, `delete(id, sha)`; one transaction each, outbox included | `InMemoryStoryStore` (with `fail_next_commit`) | Postgres; the existing file backlog for local and adopter use |
| `OutboxReader` | `outbox_after(seq, limit)`, `outbox_head` | `InMemoryStoryStore` | Postgres |
| `Checkpoints` | per-projection position | `InMemoryCheckpoints` | Postgres |
| `VectorProjection` | version-guarded `upsert`, `remove`, `search`, `reset` | `InMemoryVectorIndex` | Qdrant REST |
| `GraphProjection` | version-guarded `upsert` (replaces a node's outgoing edges), `remove`, `expand`, `reset` | `InMemoryGraph`, `FailingGraph` | Neo4j HTTP (existing `graph.rs` client) |
| `EmbeddingModel` | `model_id`, `dimensions`, `embed` | `HashingEmbedder` (deterministic bag of words) | OpenAI-compatible `/v1/embeddings` on the Spark |
| `ImportLedger` | last imported hash per story | `InMemoryImportLedger` | `stories.import_sha256` |

Application services depend only on these traits: `StoryCommands` (create, set status), `project` and `rebuild` (the projector, driving a `Projection` that `VectorSink` and `GraphSink` adapt), `GraphRagQuery` (the read path) and `Importer` (migration). Each is a single responsibility; adding a projection (GitHub issues) is a new `Projection` impl, not a change to the projector.

### Why an outbox, not a saga

No command writes to more than one store, so there is nothing to compensate. A saga would be the right tool if a write had to commit in Postgres *and* Qdrant *and* Neo4j together; the outbox removes that need: Postgres commits alone, and the projections converge after. The migration cutover below is the one multi-step process with an undo, and it is written as steps with compensations.

## What the tests prove

`cargo test --locked --manifest-path native/story-push/Cargo.toml --test story_store`, red 0/15 (every body `todo!()`), green 15/15. clippy `-D warnings` clean.

| Test | Proves |
| --- | --- |
| `ids_come_from_the_store_and_never_collide_with_imported_stories` | allocation is in the store; an explicit id moves the counter past it |
| `a_save_writes_the_story_and_one_outbox_event_in_one_transaction` | one outbox row per write |
| `a_stale_expected_sha256_is_a_conflict_and_writes_nothing` | the `expected_sha256` contract, no outbox row on conflict |
| `a_failed_commit_leaves_neither_the_story_nor_its_outbox_event` | atomicity of story + outbox |
| `accept_checks_the_callers_sha256_like_the_markdown_backlog_does` | `story_accept`'s hash check survives the move |
| `create_allocates_the_id_inside_the_store` | `story new` without a branch scan |
| `the_projector_puts_every_story_into_both_projections` | outbox to Qdrant and Neo4j, checkpoints at the head |
| `redelivering_the_outbox_changes_nothing` | at-least-once delivery is safe |
| `an_older_version_never_overwrites_a_newer_one` | out-of-order writes are safe |
| `a_failing_projection_holds_its_checkpoint_and_converges_on_retry` | a Neo4j outage mid-batch, then retry |
| `a_rebuild_from_scratch_matches_incremental_projection` | projections are disposable; garbage does not survive |
| `a_delete_removes_the_story_from_both_projections` | deletes propagate |
| `graphrag_returns_vector_hits_then_linked_stories_with_authoritative_status` | vector hit, then graph expansion both ways, status from Postgres, `stale` flag |
| `import_is_idempotent_and_refuses_a_file_that_diverged_from_a_store_edit` | shadow import, hash ledger, ID counter seeded |
| `the_hashing_embedder_is_deterministic_and_normalised` | the fake is a valid model |

Not proven here, and owned by the follow-ups: real adapters and their contract tests against Docker Postgres, Qdrant and Neo4j (as `tests/mcp_graph.rs` does for Neo4j today), concurrency under real transactions, and embedding quality.

## Migration plan

Each phase is reversible until cutover; cutover has a compensation for each step.

1. **Store and repository (shadow).** Postgres on the coffee cluster, schema migrations, `PostgresStoryRepository` with contract tests that run the same suite as the fakes. Nothing reads it yet.
2. **Shadow import.** On every `story-sync` of `main` (and once by hand per registry repository), the `Importer` loads each `backlog/*.md` file. Same hash: no-op. File changed and store did not: update. Both changed: `Diverged`, reported, nothing written. Files stay the source of truth; the store is a replica. The canonical export must be byte-identical to `story::serialize`, so a file's SHA-256 equals the store's; the prototype's `canonical` is a stand-in that the adapter replaces with the real serializer.
3. **Projections.** The outbox projector replaces the git-commit sync that feeds Neo4j (`story_graph` unchanged). The embedding server on the Spark and the Qdrant projection come up; `story_search` ships read-only.
4. **Cutover (one repository at a time).**

   | Step | Action | Compensation |
   | --- | --- | --- |
   | a | Hosted write tools return `read_only` for the repository | lift `read_only` |
   | b | Merge or close every open `story-time/<ID>` PR for it | none needed |
   | c | Final import; zero `Diverged` required | stop; resolve by hand |
   | d | Seed `id_counters` from `next_id`'s branch scan, the last one | none needed (idempotent `greatest`) |
   | e | Flip the registry entry's backend to `postgres` | flip back; export the store to files and commit once |
   | f | Lift `read_only` | |

   The hash check on accept carries over: a client's `expected_sha256` from a file read before the flip still matches the store, because the hashes are over the same canonical text.
5. **After cutover.** `backlog/` gets a README that points at the store; `story-ids` is retired; `story-link` validates IDs against the store; the CLI reads and writes through the hosted server for registry repositories. Optional: a scheduled `story export` commit (one a day).
6. **Tracker sync.** `story-sync` becomes an outbox consumer for GitHub issues, and the workflow is removed.

Rollback after cutover: `story export` writes every story's canonical file; one commit restores the file backlog with identical hashes.

## Embeddings on the Spark

- Serve an OpenAI-compatible `/v1/embeddings` endpoint on the Spark (Hugging Face Text Embeddings Inference or vLLM both do; the Spark is arm64, so the image must be arm64). Start with `BAAI/bge-small-en-v1.5` (384 dimensions), measured on our backlog by Varsity ST-060: 0.90 is the useful duplicate threshold.
- The corpus is small (about 1,500 cards across team-teddy and Varsity, under half a million tokens), so a full rebuild is minutes.
- The model id is stored with every point. A model change builds `stories_<model>` and swaps the `stories` alias after a rebuild.
- If the Spark is down, only the Qdrant projector waits (its checkpoint holds) and `story_search` returns `search_unavailable`. Writes and `story_graph` are unaffected.

## Open questions for the owner

1. **Postgres on the coffee cluster:** is there an operator already (CloudNativePG or similar) and a backup target, or does this bring the first one? This decides follow-up 1's size.
2. **Spark to cluster route:** ST-122 found no route from the Spark to ClusterIP services. The projector calls the Spark, so the question is the other direction: can a coffee-cluster pod reach the Spark's LAN address on a fixed port, or should the model server run as a pod pinned to the Spark if it is a cluster node?
3. **Varsity Core overlap:** Varsity ST-060 planned a `stories` collection in Core's Qdrant on AWS (VC-767, VI-101) for similar-story search. Should Core call story-time's `story_search` instead, so there is one index, or keep both?
4. **Markdown snapshot:** commit a daily `story export` to the repository for history and offline reading, or keep exports on demand only?
5. **Temporal:** is the Temporal server that varsity-workflow records (`temporal.temporal.svc:7233`, server 1.29.7) the coffee cluster's, and may story-time register its own namespace there?
6. **Adopters:** keep the file backend as the default for repositories outside the hosted registry (recommended), or plan a hosted-only future?

## Proposed follow-ups

| # | Story | Size | Depends on |
| --- | --- | --- | --- |
| 1 | Postgres story store on the coffee cluster: schema, migrations, backups, `PostgresStoryRepository` with contract tests shared with the fake (filed as ST-238) | 5 | ST-237 |
| 2 | Shadow import of each registry repository's backlog on `story-sync`, with the canonical export equal to `story::serialize` | 3 | 1 |
| 3 | Outbox projector feeds Neo4j; retire the git-commit sync in `graph.rs` | 3 | 1 |
| 4 | Embedding server on the Spark and the Qdrant projection | 5 | 1 |
| 5 | `story_search` MCP tool (GraphRAG), with an MCP Apps result card | 3 | 3, 4 |
| 6 | Cutover saga per repository; retire `story-ids` and per-story branches; `story-link` reads the store | 5 | 2, 3 |
| 7 | GitHub issues as an outbox consumer; remove the `story-sync` workflow | 3 | 6 |
| 8 | Deterministic ingestion as Temporal workflows in Rust: stable ids, deterministic chunking, pinned model revision, idempotent replay, rebuild-and-diff (filed as ST-239; folds in the projector half of 3 and 4) | 5 | 1 |
