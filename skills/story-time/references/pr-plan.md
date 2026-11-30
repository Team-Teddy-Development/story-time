# PR ladders and bundles

`story pr-plan` and the `story_pr_plan` MCP tool (ST-225) suggest how to deliver
stories in fewer pull requests, so fewer PRs run CI.

Before opening pull requests for two or more stories, run `story pr-plan --json`
(or the `story_pr_plan` tool) to cut GitHub runner time and CI churn. It plans
every ready story, or the stories in `--ids`, and is advisory: follow it, adjust
it, or ignore it.

- A `ladder` is stacked PRs for stories joined by `depends_on`. Open its PRs in
  order; each PR whose `base` is a number targets the branch of that PR.
- A `bundle` is one PR for several stories. Declare every id on its `Stories:` line.
- A `single` ships alone. `waiting` stories need their dependency first, and
  `unknown` stories need a size before they can be bundled.
- Bundles follow a shared `epic` or a file path the stories name in backticks,
  within `--max-points` (default 8) and `--max-stories` (default 3).

## When to use it

- "Can these ship together?", "bundle or ladder these PRs", "fewer PRs", "less CI".
- Before story-kickoff for two or more ready stories, so their branches follow the plan.

## Example

```
$ story pr-plan
8 stories in 5 PRs (3 fewer PR runs). This plan is advisory.
Ladder:
  PR 1: ST-001 (5 points) - rung 1 of 2: base on the default branch
  PR 2 (base PR 1): ST-002, ST-003 (8 points) - rung 2 of 2: base on rung 1
Bundle: PR 3: ST-004, ST-005 (3 points) - independent stories that share src/report.rs
Bundle: PR 4: ST-006, ST-011 (3 points) - independent stories that share src/other.rs
Single: PR 5: ST-008 (unsized) - not sized, so it ships alone
waiting ST-007 on ST-010
unknown ST-008: not sized
```

The JSON form (`--json`, and the tool's result) holds `stories`, `pull_requests`,
`saved`, `limits`, `definition`, and `groups`, each with `kind` and `prs`. A PR
holds `pr`, `ids`, `points` (null when a story is unsized), `base` (the PR number
it stacks on, or null), `shared`, and `reason`. It also holds `waiting` and `unknown`.

## What it reads

`status`, `depends_on`, `size`, `epic`, and file paths in backticks in the story
sections. A dependency is met when its story is `done`, `split`, or `archived`.
It writes nothing.
