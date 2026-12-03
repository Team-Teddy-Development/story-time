# ADR 0009: Store stories in Postgres, with Qdrant and Neo4j as projections fed by an outbox

Status: Proposed, 2026-12-03. Spike: ST-237, [docs/spikes/ST-237-graphrag-backlog-storage.md](../spikes/ST-237-graphrag-backlog-storage.md). It becomes Accepted when the owner accepts ST-237 and answers its open questions.

Supersedes, once accepted, for repositories served by the hosted server: Alternatives A and C of [hosted-story-mcp.md](../designs/hosted-story-mcp.md) ("files stay the source of truth", "links only in files"), and ADR 0007's "each story write lands on one branch and one pull request" (ST-133). ADR 0007's transport, scopes and Neo4j-answers-`story_graph` decisions stand.

## Context

Every story change is a file change. A hosted write opens a `story-time/<ID>` branch and a pull request (ST-133); that PR runs `test`, `Native Gitea Rust`, `story-link` and `story-ids`, and its merge runs `story-sync`, which is serialized by its concurrency group. Since 2026-11-26, 47 of the 52 commits on `main` touched `backlog/`, and 46 `story-time/*` branches exist. The backlog's own bookkeeping is most of the CI queue.

The file backlog also makes ID allocation a scan of every branch (`next_id.rs`), which still races when two writers allocate before either pushes, and it gives search only titles and grep. A sibling project's duplicate-search spike measured that embeddings at 0.90 similarity catch duplicate cards that keyword search misses.

The owner, 2026-12-03: "postgres -> state and status, qdrant -> docs, neo4 -> links", "can live on the coffee cluster", "we can add a embeding model on the spark". Precedent: a sibling project's ADR keeps its process data in its core service's Postgres, because the data layer owns process data too.

## Decision

**Postgres is the system of record.** One `stories` row per story holds its indexed fields (repository, title, status, type, size, epic), the whole Markdown document, a `version` that rises on every write, and a `sha256` over the canonical export. `story_links` holds `depends_on`, `relates_to` and the epic as rows. Nothing else is authoritative.

**Every write is one transaction:** the story row, its link rows, and one `outbox` row `(seq, story_id, version)`. The write tools keep `expected_sha256`: a mismatch returns `conflict` and writes nothing, as today. The hash is over the canonical Markdown export, so a client holding a file's hash during migration can still write against the store.

**IDs come from the store.** `id_counters(prefix, last)` is advanced with one `UPDATE ... RETURNING` inside the create's transaction, and any save of an explicit ID moves the counter past it. Branch scans end.

**Qdrant and Neo4j are projections, never written by a command.** A projector, run as a Temporal workflow in Rust on the coffee cluster (one per projection, fixed workflow id), reads the outbox after its own checkpoint (`projection_checkpoints`), loads the story's *current* row, and upserts it, guarded by `version`. Each projection has its own worker and checkpoint, so a Qdrant or Spark outage never stalls Neo4j. Delivery is at least once; upserts are idempotent; a failure holds the checkpoint and the next run retries. `rebuild` recreates either projection from Postgres alone. This is the transactional outbox pattern; there is no distributed transaction and no compensation step, because no write spans two stores.

- **Qdrant** holds one point per story in a `stories` collection: the embedding of the title and Markdown, and a payload of id, repository, status, title, version and model id. A model change builds a new collection and swaps an alias, never mixes models.
- **Neo4j** keeps the existing sidecar and schema (`Story`, `Epic`, `DEPENDS_ON`, `RELATES_TO`, `IN_EPIC`). Only its feeder changes, from a git-commit comparison to the outbox. `story_graph`'s contract is unchanged.
- **GitHub issues** (`story-sync`) become a third outbox consumer in a later slice, so tracker sync stops being a CI job on `main`.

**Embeddings run on the Spark.** An `EmbeddingModel` port; the adapter calls an OpenAI-compatible `/v1/embeddings` endpoint served on the Spark. The starting model is `BAAI/bge-small-en-v1.5` (384 dimensions), the model that duplicate-search spike measured on 1,429 of our cards.

**The read side is GraphRAG.** A new `story_search` tool embeds the question, takes the nearest stories from Qdrant, expands their links in Neo4j to a bounded depth, then hydrates every result from Postgres. Status always comes from Postgres; a result whose projected version is behind is flagged `stale`.

**Markdown becomes an export.** `story export` writes the canonical files on demand. Whether a scheduled snapshot is committed (one commit a day, not one per story) is an open question.

**Ports, so both backends live side by side.** `StoryRepository` (with `StoryReader`), `OutboxReader`, `Checkpoints`, `VectorProjection`, `GraphProjection` and `EmbeddingModel` are traits; the application code depends only on them. The file backlog stays as a `StoryRepository` for local use and for adopters who install story-time without a server. The hosted server for team-teddy repositories uses the Postgres repository.

**Hosting.** Postgres, Qdrant and the projector run on the coffee cluster beside the story-time pod and its Neo4j sidecar, deployed through the cluster's GitOps repository like the rest. Nothing is deployed by this ADR.

## Consequences

- A story change is a row write. No branch, no PR, no CI run. Code PRs still declare `Stories:`, and `story-link` checks those IDs against the store instead of `backlog/`. `story-ids` is retired.
- The story-time pod stops being cache only. Postgres needs a persistent volume, scheduled backups with a tested restore, and a migration tool. Losing Postgres loses data unless restored; losing Qdrant or Neo4j loses nothing, because `rebuild` recreates them.
- Story history moves from `git log backlog/` to the `## Changelog` section (unchanged) plus the outbox and a `story_events` table. Reviewing a story change in a PR diff is no longer possible.
- Editing a story needs the hosted server (or the CLI pointed at it). Hand-editing a file and pushing no longer changes the backlog after cutover.
- Two store technologies more to run (Postgres, Qdrant) and one model server on the Spark. The read path degrades rather than fails: with Qdrant or the Spark down, `story_search` returns `search_unavailable` and every other tool works; with Neo4j down, `story_graph` returns `graph_unavailable` as today.
- The projection lag is visible: each search result can be flagged `stale`, and each projection's checkpoint against the outbox head is a metric (`story_time_projection_lag`).
