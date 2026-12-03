# Story-time development

## Find the story before editing

Use this repository's installed native `story` executable for `init`, `push`,
`adopt`, `plan`, `config`, `show`, `secret`, `issues` (a read-only list of open Gitea issues), `list`, `lint`, `stats`, `note`, `set`, `split`, `sprint`, `forecast`, `estimates`, `burndown`, `burnup`, `machine`, `mcp`, `export`, `new`, `rank`, `pr-plan`, `assignment`, `table`, `judge`, `group`, `taxonomy`, `check-pr`, `sync-merge`, `toil` (the toil ledger: count routine work done by hand), `help`, and
`metrics` (read-only delivery figures from changelog status events), and `released` (read-only: which done stories a running commit contains).
Build it with `cargo install --path native/story-push --locked`.
Native `story` runs every command and needs no Node or
`STORY_TIME_LEGACY_CLI`. Retain the Node CLI and the old init source as
history; exercise setup through native `story init`.

1. Read `.story-time/settings.json` with `story config --json`.
2. Read the requested story with `story show ST-###`. Otherwise, search `story list --json` for the requested outcome.
3. If no story covers the work, fetch remote branches, then use story-create before implementation.
4. Refine the story, run story-ready, and write the kickoff test plan before code changes. Work only within its criteria.
5. Declare `Stories: ST-### (#issue)` in the PR body. Run story-accept with evidence before closing the story.

These steps apply to subagents. Keep local stories in `backlog/` and mirror them to the configured GitHub repository.
Follow the configured sync mode. With `auto`, publish story changes after the applicable approval-policy steps without a separate owner confirmation.

## Delivery

New and replacement executable implementations and tests use Rust.
Run the existing Node tests and the Rust mandate tests before delivery.
PRs must pass `story-link` and `story-ids`.
An `incident` label exempts a PR without references from story-link; file its bug story within one business day.
For check behavior, commands, and branch protection setup, read `docs/dogfooding.md`.

The initial setup story bootstraps this mandate. Its initial draft precedes enforcement; retain that history.
