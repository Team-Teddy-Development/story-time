# ST-233 spike: generative UI for story-time MCP results

Question: when someone asks about the backlog through the story MCP, can the answer render as a rich card instead of JSON, and is OpenUI the way to do it?

Answer: **yes to the card, no to OpenUI as the mechanism.** The story MCP's users see its results inside hosts that we do not own (Claude Desktop, claude.ai, Claude Code, Codex). The standard way for an MCP server to put UI in those hosts is the MCP Apps extension (`io.modelcontextprotocol/ui`). This branch adds it to `story mcp` with a story card for `story_show`, no new dependency, and a test-enforced safety contract. OpenUI fits only if story-time grows its own web front end, or later as a renderer inside an MCP App.

## Where story results surface today

- `story mcp` (stdio, local) and `story mcp --http` (hosted, ADR 0007) serve the same tool table from `native/story-push/src/mcp.rs`.
- Every tool call already returns `structuredContent` plus the same JSON as a text block. The model reads it and writes prose. Nothing renders it.
- There is no story-time web UI. The hosts are the UI.

## OpenUI, evaluated

OpenUI (thesysdev/openui, MIT; `@openuidev/react-lang` 1.2.0, `@openuidev/lang-core` 0.3.0, `@openuidev/react-ui` 0.20.2 on 2026-12-02) is a generative UI framework. The model is prompted with a component library and writes **OpenUI Lang**, a compact streaming DSL; a renderer in **your** front end (React first; Vue, Svelte and Angular runtimes exist) parses the stream into components defined with Zod schemas and React render functions. It can call MCP tools from the rendered UI through its `toolProvider`. Its docs do not mention MCP Apps.

| Need | OpenUI | MCP Apps |
| --- | --- | --- |
| Renders in Claude Desktop / claude.ai | No: needs a chat front end we own | Yes: the host iframes the view |
| Who writes the UI | The model, per answer (OpenUI Lang) | Us, once per tool (HTML view fed the tool result) |
| System prompt control | Required (component library prompt) | Not needed |
| Server change | None, but a new web app, LLM calls and keys | `resources/*` + `_meta.ui` on the tool; no new crate |
| Determinism and testability | Model output varies per answer | Same data gives the same card |
| Hosts without UI (Claude Code terminal) | n/a | Unchanged: they read the same JSON |

The data the story tools return has a fixed shape, so a fixed view per tool gives the same card every time, costs no tokens to lay out, and can be tested. OpenUI's strength is layouts the model composes ad hoc, which is not what "show me ST-136" needs.

## What the proof of concept does

![Story card, light](ST-233-assets/story-card-light.png)

![Story card, dark](ST-233-assets/story-card-dark.png)


- `tools/list`: `story_show` carries `_meta.ui.resourceUri = "ui://story-time/story-card.html"` (and the flat `ui/resourceUri` key of the early drafts). No other tool names a view.
- `capabilities` adds `resources`. `resources/list`, `resources/templates/list` and `resources/read` work in both protocol eras and over HTTP (one shared `METHODS` list now drives stdio dispatch and the HTTP era check; `Mcp-Name` is matched against `uri` for resource calls).
- `resources/read` returns one self-contained HTML document, MIME `text/html;profile=mcp-app`, with `prefersBorder` and a CSP that asks for no connect or resource domain.
- The card speaks the MCP Apps view protocol over `postMessage`: `ui/initialize` → `ui/notifications/initialized`, renders on `ui/notifications/tool-result`, follows `host-context-changed` (light/dark and host CSS variables), reports `size-changed`.
- It shows id, status, type, size, epic, repository, issue, a blocked or open-proposal banner, the story statement, criteria progress (Acceptance Criteria, or Exit Criteria for spikes), dependencies, and the other sections folded.
- Interactive: a dependency chip calls `story_show` **through the host** (`tools/call`) and shows that story inline; "Refine" and "What blocks it?" send a user message to the conversation (`ui/message`).
- Views are rows in `src/mcp/apps.rs` (`VIEWS`), so another tool's view is a row plus an HTML file (open/closed: the protocol layer does not change).

Safety contract, enforced by `tests/mcp_apps.rs`: story text is untrusted, so the card writes it only through `textContent` (no `innerHTML`, `outerHTML`, `insertAdjacentHTML`, `document.write`, `eval`), loads nothing from outside the document (no `<script src>`, `<link>`, URLs, `@import`, `fetch(`), and reaches story-time only through the host, which applies its own approval to each tool call.

Verification: red 0 of 5, green 5 of 5 in `tests/mcp_apps.rs`, plus the existing protocol tests updated for the new capability. A scripted fake host (Playwright, outside the repo) loaded the view in a sandboxed `allow-scripts` iframe, completed the handshake, rendered a real `story_show` result, and exchanged `tools/call` and `ui/message` with it. **Not yet verified in a real Claude host**; that is the first next step.

## Which tools benefit from a view

Ranked by value to someone asking in chat, against the cost of the view.

| Rank | Tool | View | Why |
| --- | --- | --- | --- |
| 1 | `story_show` | Story card (this spike) | The most common question; JSON of a whole story is hard to scan |
| 2 | `story_burndown` | Line chart, ideal vs remaining | A chart is the point of the tool; `burndown_svg.rs` already draws one |
| 3 | `story_forecast` | Percentile range (50/85/95) with dates | Probabilistic output reads badly as numbers |
| 4 | `story_velocity` | Bars per sprint with the average | Same reasoning, small view |
| 5 | `story_list` | Board by status; a card opens `story_show` through the host | Scanning a backlog; reuses the card |
| 6 | `story_graph` | Dependency graph, blocked nodes highlighted | High value, but needs a layout algorithm inlined |
| 7 | `story_pr_plan` | Ordered PR checklist | Moderate; text is already close |
| 8 | `story_lint` | Findings grouped by story and severity | Moderate |

No view: `story_config`, `story_repos`, `story_comments`, and the write tools (`story_update`, `story_accept`, `story_note`, `story_create`, `story_edit_criteria`, the blocked tools). Their result is a short acknowledgement, and a view that writes would put a second approval path beside the host's.

## Where OpenUI could still fit

1. **A story-time web app.** If story-time gets its own front end (a team dashboard or a hosted chat over the hosted MCP), OpenUI's Agent Interface with `toolProvider` pointed at `story mcp --http` is a good fit, and the deterministic views above can be reused as components.
2. **Ad hoc compositions inside an MCP App.** A `story_compose` view could inline `@openuidev/browser-bundle` and a story-time component library, with Claude passing OpenUI Lang as the tool argument ("compare these three stories"). Costs: a large inlined bundle, a component prompt in the tool description, and model output that varies per answer. Worth a second spike only if people ask for layouts the fixed views do not cover.

## Recommended next steps

1. Try the branch in Claude Desktop with the local stdio server and in claude.ai against the hosted server; record what each host renders (story ST-234, size 1).
2. Ship the `story_show` card behind no flag once (1) passes; document it in the README MCP section (with 1).
3. Burndown, forecast and velocity views as one story, sharing a small inline chart helper (size 3).
4. `story_list` board reusing the card (size 3).
5. `story_graph` view (size 5), after a layout choice.
6. Revisit OpenUI when a story-time web front end is on the roadmap.
