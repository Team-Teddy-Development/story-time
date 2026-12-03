# Native story push

## Build and verify

Run from the repository root:

```sh
cargo fmt --manifest-path native/story-push/Cargo.toml --check
cargo clippy --manifest-path native/story-push/Cargo.toml --locked --all-targets -- -D warnings
cargo test --manifest-path native/story-push/Cargo.toml --locked
cargo build --manifest-path native/story-push/Cargo.toml --release --locked
```

The Rust integration tests invoke the compiled `story` executable. They check the original empty-backlog failure, sync off, missing selectors, read-only planning, and Gitea create/update/link behavior. The native-path tests remove Node from `PATH`. Gitea tests use a loopback server; GitHub and ADO tests use compiled Rust platform-CLI stubs. No test creates production issues.

The retained Node reference suite runs with `node scripts/run-tests.mjs`. It does not prove the native replacement. Both suites run in CI.

## Install

```sh
cargo install --path native/story-push --locked
story push --all --dry-run --json
```

If `story` already exists, preserve that exact entry before replacing it. Record its symlink target or save the executable. Install the new binary at the same path, then run the native regression against that installed path:

```sh
STORY_TIME_TEST_BIN="$(command -v story)" cargo test --manifest-path native/story-push/Cargo.toml --locked --test cli
```

To recover the previous installation, restore the saved executable or symlink and its runtime setting. Do not remove a checkout used by other commands until its replacement is configured.

Sync policy still applies during dry-run. Projects with sync off reject push. For a project with sync enabled, an empty backlog produces `{"ok":true,"plan":[]}` without a token, tracker process, or network request. An empty non-dry push also performs no operations.

## Idempotent push (ST-221)

Every push that creates, links or updates a tracker item records `tracker_hash` in the card: a hash of what the tracker receives (the card without `remote_url`, `updated`, `pending_create`, `tracker_hash` and the Changelog section, plus the rendered tracker card). A later push of a linked card whose content still matches its hash plans `unchanged`, makes no tracker call and leaves the card bytes alone; `--json` lists it under `unchanged`. An update writes back only the new hash (and a changed `remote_url`), never an "updated tracker item" changelog line or a new `updated` date. `story push --force` resends an unchanged card.

`story sync-merge` skips, with reason `unchanged`, a card in its range whose tracker content is the same at the range start and HEAD, so a commit that only records a push makes no issue update. It compares the two revisions rather than trusting the stored hash, so a merged revert of a card still reaches its issue. `sync-merge --all` (the weekly run) mirrors every linked card and repairs any drift.

## Scope and language audit

| Implementation | Language | Role | Conversion state |
|---|---|---|---|
| `native/story-push/src/main.rs` | Rust | Installed command dispatch; push never enters Node | Converted |
| `native/story-push/src/lib.rs` | Rust | Arguments, settings, repository selection, planning, saga, atomic linking | Converted |
| `native/story-push/src/story.rs` | Rust | Story format, tracker cards, linking, changelog | Converted |
| `native/story-push/src/gateway.rs` | Rust | Tracker credentials, Gitea HTTP, GitHub/ADO platform interfaces | Converted |
| Native unit/integration tests and `tests/empty-push.rs` | Rust | Direct CLI regression, domain, credential, tracker, and rollback checks | Converted |
| Existing `story.mjs` push code and Node tests | JavaScript | Preserved reference; not the supported native push execution chain | Inactive for native push |
| Other Node commands, domain helpers, and skill installer | JavaScript | Non-push behavior retained behind the dispatcher | Out of scope |
| `gh`, `az`, `git`, Node for non-push commands | External programs | Existing platform interfaces | External interface, not replacement implementation |
| Cargo manifest/lockfile, workflow, settings, Markdown stories, fixtures | Configuration/data/documentation | Build, CI, and inputs | Not executable implementation |
| Cargo dependencies | Third-party Rust | HTTP, TLS, JSON, time | Third-party dependencies |

The Rust conversion gate applies to the active push chain, not the whole repository. The supported native entry point has no Node step. Direct `node story.mjs push` is preserved historical behavior and is not the migrated interface.

## Acceptance gates

| Gate | Evidence | State |
|---|---|---|
| Empty `--all --dry-run` succeeds without credentials or writes | Original three-test regression included in native CLI suite | PASS locally |
| Missing selector and disabled sync remain rejected | Native CLI control tests | PASS locally |
| Existing create/update/skip plan and links remain supported | Native CLI planning and loopback Gitea tests | PASS locally |
| Native tracker implementations and credential boundaries work | Rust Gitea mock servers, Rust `gh`/`az` stubs, local-secret tests | PASS locally |
| Failure rollback preserves local files and reports compensation failures | Rust saga regression with create failure and concurrent edits | PASS locally |
| Rust conversion audit has no active in-scope non-Rust implementation | Scope audit above; Node-free CLI tests | PASS locally |
| Native and retained reference suites pass | 28 Rust tests; 408 existing Node reference tests | PASS locally |
| Installed binary and independent source review | Installed ARM64 ELF matches release SHA256; original three-test regression passes against it; Jev actual-source review noul 0.90 | PASS locally |
| Real tracker synchronization | Installed native push creates legitimate tracking issue ST-003 / GitHub #18; independent readback confirms it | PASS |
| Exact-head remote CI and required repository review/integration | PR20, exact-head CI, typed Jev source review, and normal protected merge under the owner-approved solo-owner policy in ADR0004 | UNMET until current remote results/review and merge are recorded |

## Root cause and lesson

`es_9c55035c0ff8` is a selector-validation error, not a tracker-authentication error. The old handler treats all empty target arrays as missing arguments. The replacement validates whether a selector exists separately from the number of selected stories. It completes the plan before constructing a gateway.

The regression was committed red before the replacement. Native source correction is `cb9f9eeaa4e122ee7da566a7bfa040b3e24e220f`. The installed release SHA256 is `7982eca493c90611588a51c155cbd5ee8adf70ae73e78d56f432754e53e87f46`. Its assertions remain unchanged; its invocation now selects the compiled native executable when Cargo supplies it or `STORY_TIME_TEST_BIN` is set. Without either, the standalone regression can still reproduce the historical Node defect. Do not mark a session follow-up as a source fix. Attach the implementation commit and actual native CLI evidence when resolving the fingerprint.

The sentinel `fixed` resolver does not currently accept the original CLI or Rust RED evidence: it returns `verification test is not present in the original absolute failing command`. Do not claim a successful ledger resolution. The implementation and installed behavior have separate direct evidence in ST-003; previous session-task clearances remain history, not fix attestations.

Remote updates retain the previous contract: they are not automatically reversible. New remote creates and local links are compensated in reverse order. Report failed compensations instead of hiding them or treating a partial remote update as a successful transaction.

An update changes only the labels that the push itself changes. Gitea gets one add request for missing story-time labels and one delete request for each stale story-time label; it never replaces the full label set. GitHub uses `gh issue edit --add-label` and `--remove-label`. Two pushes that change different labels on one issue at the same time therefore both keep their change, and labels that a person adds stay on the issue. `native/story-push/tests/concurrent_labels.rs` holds both pushes after their issue reads and checks the final Gitea label set.

Azure DevOps has no add or remove call for tags, so push computes its tag change from its first read of the work item: the story-time tags it adds and the stale story-time tags it drops. It sends that change as a JSON Patch through `az devops invoke` with a `test` on `/rev` and an `add` of the whole `System.Tags` value. If the revision check fails and a fresh read shows a newer revision, push applies the same change to the fresh tags and tries again, up to five times. If the revision did not change, the write failed for another reason, and push reports that error. The title, description, and other fields still go through `az boards work-item update`, without `System.Tags`. `native/story-push/tests/concurrent_ado_tags.rs` runs two pushes against a Rust stub `az` that enforces the revision check, holds both pushes after their reads, and checks the final tags. The `az devops invoke` arguments and the conflict behavior are verified only against that stub, not against a live Azure DevOps organization.

Before each create, push writes `pending_create: <date>` into the story frontmatter. Linking the created item removes it. If the create fails or its answer never arrives, the field stays. The next push then searches the tracker for one open item whose title starts with `<ID>: ` and links it instead of creating another. If it finds none, it creates one item. If it finds more than one, it stops and asks for a manual link. A done, split, or archived story that still has the field is planned as `reconcile`: push links the one matching open item and closes it to match the story, or skips the story when no item matches. GitHub lists up to 1000 open issues, Gitea pages through open issues, and Azure DevOps runs a WIQL title query.

`story issues --state open [--limit 200] [--json]` lists open Gitea issues for the gap-sweep tracker collector. It uses the same Gitea gateway and stored credential as push, sends only GET requests, pages 50 issues at a time until an empty page or the limit, and drops pull requests. Its JSON is an array of `{number, title, labels, body, url}`. The token never appears in its output. Other trackers exit with an error that points GitHub projects to `gh issue list`. `native/story-push/tests/open_issues.rs` checks this against a loopback Gitea server.

`story check-pr [--body-file F] [--json]` checks a pull request for the `story-link` workflow (ST-152). The body comes from `--body-file`, else `PR_BODY`. `IS_INCIDENT=true` exempts rules 2–4. `STORY_ACCEPTANCE` is `warn` (the default) or `fail`; any other value exits 2. `REPO` names the repository for `gh api repos/{REPO}/issues/{n}` lookups. With `tracker: gitea`, lookups instead use the Gitea API (`GET /api/v1/repos/{owner}/{repo}/issues/{n}` on `gitea.baseUrl`, with `GITEA_TOKEN` or the stored `gitea` secret) and need no `gh`, so the check runs in Gitea Actions with the same messages and exit codes (ST-161); without a token every lookup is a `#N: issue lookup failed` finding. Rule 1 (the link rules) always fails: every ID has a card, and every `#N` is a story issue, not a pull request. Rules 2–4 warn or fail by mode: each reference not marked `(partial)` names a `done` card with every criterion ticked; it has a `remote` that matches its `(#N)` (skipped with `sync: off`); and each closing keyword targets an issue that an accepted reference covers, or an issue that is not a story issue. Findings go to stderr as `FAIL:` plus `::error::`, or as `::warning::`; stdout carries only the PASS line or, with `--json`, the report. It exits 0 on pass or warn, 1 on failure, and 2 on a usage error. Design: `docs/designs/merge-sync-design.md`.

`story sync-merge [--all] [--workflow F] [--json]` runs in the `story-sync` workflow after a push to the default branch (ST-151). It needs `GITHUB_REPOSITORY` and `GITHUB_REF_NAME` unless `--all` is given, and refuses (exit 2) when `GITHUB_REF_NAME` is not the default branch. With `sync: off` or a tracker other than GitHub it reports `skipped (<reason>) at <sha>` and calls nothing. The range starts at the head commit of the last successful push-triggered run of `--workflow` (default `story-sync.yml`) and ends at HEAD, walked by first parent; with no such run, or an anchor that is not an ancestor of HEAD, it takes the `--all` path. It mirrors every card the range changed and every card a merged PR names, as `story push` would write them, without writing any card file. Each merged PR gets one comment, `Merged in #<PR> (<sha>)` with the marker `<!-- story-time:v1:merge-sync=<sha> -->`, on each issue it names; a card that no PR names and whose status changed gets one `Status <status> from <commit>` comment with the marker `merge-sync-state=<commit>`. A marker counts only in a comment by `github-actions[bot]` (user ID 41898282). Failures are retryable (5xx, rate limit, timeout, authentication; exit 1, so the next run repeats the range) or permanent (404, 410, a transferred issue, a reference mismatch; reported, exit 0). `--all` mirrors every linked card at HEAD and posts no comments.

With `tracker: gitea` (ST-157), `story sync-merge` reads Gitea 1.21's API: the closed-pull list (matched by `merge_commit_sha`, at most 40 pages of 50 per run), the issue comments, and the token's own user (`/api/v1/user`), whose comments alone count as markers. Gitea has no run-history API, so a push run passes `--from <before>`; a zero or non-ancestor `--from` takes the `--all` path. Without `--from`, the range falls back to `--all` with the reason `run history cannot be read`.
