# Story file format

One file per story at `backlog/<ID>.md`: flat YAML frontmatter, then `##` sections.

```markdown
---
id: ST-012
title: Reset password via emailed link
status: refined            # draft | refined | ready | in-progress | done | split | archived
type: story                # story | spike | bug | chore
epic: EP-002
persona: registered user
value: 8                   # user/business value          (1 2 3 5 8 13 20)
time_criticality: 5        # cost of waiting               (1 2 3 5 8 13 20)
risk_reduction: 3          # risk reduction / enablement   (1 2 3 5 8 13 20)
size: 3                    # relative effort               (1 2 3 5 8 13 20)
sprint: 2026-S23           # optional: the sprint the story is in (YYYY-Snn)
built_by: factory          # optional: factory | person, written by the merge hooks
depends_on: [ST-010]
relates_to: [VC-109]      # optional: related stories that do not block this one
state_machine: model/state/enrollment.toml   # optional, see below
parent: ST-004             # set on children of a split
children: []               # set on a split parent
created: 2026-11-01
updated: 2026-11-04
---

## Story
As a registered user, I want to reset my password via an emailed link, so that I can regain access without contacting support.

## Persona
- Who: registered user
- Sign in as: UAT role `fan` (no password; the secret stays in the repo persona store)
- Playbook: derive
  Or give an existing path, such as `docs/runbooks/password-reset.md`.
  `derive` means **story-kickoff** writes each AC's `verify:` line from the
  criterion and `## User journey` when present.
- Success: the user receives one single-use link and can sign in with the new password

## Acceptance Criteria
- [ ] Given a registered email, when I request a reset, then a single-use link valid for 30 minutes is emailed.
  verify: `cargo test --locked --test reset_contract requesting_a_reset_emails_a_single_use_link`
- [ ] Given an expired link, when I open it, then I see "link expired" and can request a new one.
  verify: `cargo test --locked --test reset_contract expired_token_yields_link_expired`

## Notes
Conversation, decisions, estimate rationale, links to designs.

## Out of Scope
- SMS reset (ST-020)

## Test Plan
Optional human planning notes only. Agents do not need this section: kickoff
writes `verify:` on each AC, and accept records the run under `## Evidence`.

## Evidence
Required at accept, with one block per AC:

### AC1
verify: `cargo test --locked --test reset_contract requesting_a_reset_emails_a_single_use_link`
commit: `abc1234`
observed: `test result: ok. 1 passed; 0 failed`

### AC2
verify: `cargo test --locked --test reset_contract expired_token_yields_link_expired`
commit: `abc1234`
observed: `test result: ok. 1 passed; 0 failed`

## Changelog
- 2026-11-01 created
- 2026-11-04 set size=3 — planning poker, anchors ST-003 (2) and ST-007 (5)
```

`story-kickoff` requires a filled `## Persona` (or `N/A`) before build. On
`Playbook: derive`, it writes `verify:` on each AC from the criterion and
`## User journey` when present. `story-ready` routes `persona.playbook` and
`ac.verify` lint findings. `story-accept` refuses done until `## Evidence`
holds one block per AC with the command, commit SHA, and observed output.

`sprint:` puts the story in a sprint. Set it with `story set <id> sprint=2026-S23`
(or `story_update`), which logs `set sprint=2026-S23` in the changelog; `sprint=`
removes it. The changelog is the history: `story sprint show` and `story metrics`
read what a sprint committed to, added, dropped and finished from those lines, and
read points from the last `set size=` before the story entered the sprint. The
sprint's dates come from settings, not the story: `team.sprintDays` (working
days), `team.sprintAnchor` (`{"date": "2026-01-05", "tz": "America/Chicago"}`, the
weekday the first sprint starts; each sprint runs `sprintDays` working days and
numbering restarts at `S01` for the first sprint that starts in each year) and an optional
`team.sprints` list of `{id, start, end, goal}` that overrides single sprints.
`story lint` reports `sprint.format` as an error when `sprint` is not `YYYY-Snn`.

`built_by:` says who built a done story: `factory` or `person`. The merge hooks
write it; `story set <id> built_by=robot` exits 1 with `built_by must be factory
or person`, and `story lint` reports `built_by.value` as an error for any other
value. `story estimates` reads it, and a story without it counts as `unknown`.

`state_machine:` names the lifecycle model the story moves an entity
through, relative to the repo root (see the **state-machine** skill).
`story lint` reports `state_machine.exists` as an error when the file is
missing.

An open spike must be listed in at least one story's `depends_on`, or
`story lint` reports `spike.unblocks` as an error.

`depends_on` and `relates_to` can name a story of another repository of the
same org by its bare id, such as `VC-109`. `story lint` sees one repository,
so it reports such a link as the warning `independent.foreign_unresolved`.
`story mcp` with a `--root` for each repository checks the link:

- `independent.deps` is an error when no repository has the story.
- `links.ambiguous` is an error when two repositories declare the prefix of
  the id. Each repository declares the `prefix` in its settings.
- `links.prose_mention` is a warning when the text names a story of another
  repository that no link field lists.
- `links.undeclared_prefix` is an error on a hosted server (`story mcp --http
  --registry`) when the registry does not declare the prefix of the story for
  its repository. The registry declares the prefixes there, not the settings.
- A spike is unblocked when a story of any repository lists it.

Spikes replace `## Story` / `## Acceptance Criteria` with `## Question` and
`## Exit Criteria`, and need `timebox:` (e.g. `2d`) instead of `size`.

Bugs keep the user statement, written as the behaviour the user expects, and add
`## Steps to Reproduce`, `## Expected`, and `## Actual`.

Frontmatter supports scalars, numbers, and inline lists only. No nesting.
