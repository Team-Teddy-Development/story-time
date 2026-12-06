# Japanese delivery models in the story lifecycle

## Status

Accepted by the owner on 2026-12-05. The owner asked which of the 13 Japanese cultural models belong in Story Time as well as varsity-home.

## Context

varsity-home owns the canonical 13 concepts, one ADR each from `0017` to `0029`, with a registry that generates them. Story Time owns the delivery lifecycle: framing, refinement, kickoff, build, acceptance, and retrospective. A concept helps only if it changes what a delivery skill does at one of those points.

Story Time also has a compatibility contract. `story lint` must match the Node CLI output byte for byte. Several concepts need judgment, and a per-story lint code for them would be false precision. So this repository does not copy home's `jp.*` lint rules.

## Decision

Adopt a delivery subset at the lifecycle point that owns it.

| Concept | Home ADR | Story Time surface | Delivery rule |
|---|---|---|---|
| Fu | 0017 | **story-map** | An epic map names the large problem and the measure before its backbone. |
| Root cause | 0018 | **story-kickoff** | A bug's first test fails at the first wrong state, not at the symptom. |
| Ringi | 0019 | **refinement** and **story-map** | A decision that reverses a prior decision names who was consulted and what changed. |
| Hansei | 0021 | **retrospective** | Every retrospective includes a missing-stretch section, and success does not skip it. |
| Omotenashi | 0022 | **acceptance-criteria** | User-facing criteria include the guest's recovery path, not only the happy path. |
| Kaizen | 0025 | **retrospective** and `story toil` | Improvement actions are small, owned, measured, and revisited. |
| Gemba | 0026 | **story-accept** | Acceptance evidence comes from the running surface or a direct observation. |
| Wabi-sabi | 0027 | **story-accept** | A known imperfection may be accepted only with a reason and a review condition. |
| Ma | 0029 | **refinement** and **story-map** | A contested decision names a reflection interval before it closes. |

The remaining concepts stay canonical in home and inform the portfolio rather than a story: radical pivots (0020), diversification (0023), Chowa and Kyosei (0024), and Shinise (0028).

Home's `scripts/japanese_models.rs` is the source of truth for the list. Story Time links it and never forks it.

## Enforcement

- The **retrospective** skill records Hansei and Kaizen, and `story toil` keeps the Kaizen ledger.
- The **story-accept** skill requires Gemba evidence and an explicit Wabi-sabi entry for accepted imperfections.
- The **story-kickoff** skill names the first wrong state before writing a bug's first test.
- The **story-map** skill names the Fu problem and measure for an epic.
- The **refinement** and **story-map** skills record Ringi and Ma for contested decisions.
- The **acceptance-criteria** skill adds Omotenashi's recovery-path question for user-facing stories.
- `native/story-push/tests/japanese_delivery_models.rs` fails when a skill drops a required clause or when this ADR loses a home link.

## Consequences

- A story carries the concepts at the point where they change a decision.
- The Node compatibility contract of `story lint` stays intact.
- Home and Story Time do not maintain two lists. Story Time's ADR and skill clauses point at the home ADR numbers.
- A concept that cannot be checked stays a named review step, not a fake rule.

## Alternatives considered

- **Copy all 13 ADRs into Story Time.** Rejected: two sources of truth drift, and half the concepts do not attach to a story.
- **Add per-story `story lint` codes.** Rejected: it breaks the Node parity contract and turns judgment into false precision.
- **Keep the concepts only in home.** Rejected: delivery is where the practices either happen or do not.