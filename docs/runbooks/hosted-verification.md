# Hosted story server: verification and owner handoffs

Replace `story.example.com`, `example-org`, `registry.example.com:5000` and
`example-org/deploy-config` with your deployment's host, forge org, image registry and
deployment configuration repository. The repositories a server serves are deployment
configuration (its `--registry` file), not part of this repository.

This runbook closes the open criteria of the hosted story server stories that an agent in a
cloud session cannot check, because the server, the cluster, Gitea and Grafana are not
reachable from there. Each section lists what only the owner can do, then the exact check and
what to record in the story's Evidence.

| Issue | Story | What is left |
|---|---|---|
| #359 | ST-158 | Roll out an image with ST-148, then the schema check. Writes need the cluster DNS fix. |
| #302 | ST-136 | Criterion 5: GitHub reachable from the pod (cluster DNS). |
| #369 | ST-162 | Register example-workflow, give the App access, restart, check. |
| #374 | ST-226 | Shipped in code; roll out the image so one unavailable repository stops blocking the rest. |
| #303 | ST-137 | App write permissions and a sandbox repository, then the graph, write and comment checks. |
| #28 | ST-008 | Criterion 2: the Grafana filters, signed in as the owner. |
| #19 | ST-002 | Criterion 3: Cartographer admission and the authenticated portfolio readback. |

## The read-only check

`scripts/hosted-check.mjs` (ST-227) runs every read-only check in one go. It needs Node 20 or
later and a read token of the server's `clients.toml`. It never prints the token.

```sh
STORY_TOKEN="$(cat ~/.config/story-time/read-token)" \
  node scripts/hosted-check.mjs --url https://story.example.com \
  --expect-repo example-core --expect-repo example-web --expect-repo example-mcp
```

It prints one line per check and exits 0 only when every line is `PASS`:

| Line | Passes when | Evidence for |
|---|---|---|
| `healthz`, `readyz` | each answers 200 | ST-136 criterion 1 |
| `auth` | `/mcp` without a token answers 401 | ST-136 criterion 2 |
| `schema` | the `story_repos` output schema sets no `additionalProperties: false` | ST-158 criterion 1 (the server runs ST-148) |
| `repo <key>` | the repository is `ready`, and its last error is not a failed name lookup | ST-136 criterion 5, ST-158 criterion 2 |
| `expect <key>` | the repository is listed, `ready` with no last error, and `story_list` returns a card | ST-162 criteria 2 and 3 |

Compare each `repo` sha with `gh api repos/Example-Org/<name>/commits/main --jq .sha`.
Paste the output into the Evidence of each story it proves, with the date and the image tag.

## 1. Roll out the current image (unblocks #359 criterion 1 and #374)

ST-148 (open output schemas) and ST-226 (an unavailable repository fails only the stories
that need it) are server code, so the deployed image must be rebuilt after the pull request
that carries them merges.

1. Build and push the image from the merge commit with `docs/runbooks/story-time-image.md`.
2. `cc_deploy(app: "story-time", file: "k8s/story-time/30-deployment.yaml", image: "registry.example.com:5000/story-time", tag: "<sha>-amd64")`, then `cc_status(app: "story-time")`.
3. Run the read-only check. `schema` must pass. Before the rollout it fails with
   `story_repos output schema refuses added fields at /, /properties/repositories/items`,
   which is the client error in #359.

## 2. Cluster DNS (unblocks #302 criterion 5 and #359 criterion 2)

Owner or cluster agent: fix the CoreDNS replica that answers SERVFAIL for external names
(`the cluster configuration repository` issue 52).

The story image has no `curl`, so check from an ephemeral container in the pod's network
namespace:

```sh
POD=$(kubectl -n story-time get pod -o name | head -1)   # one replica
kubectl -n story-time debug "$POD" --image=curlimages/curl:8.11.1 --target=story -- \
  sh -c 'for i in 1 2 3 4 5; do curl -sI -o /dev/null -w "%{http_code}\n" https://api.github.com; done'
```

Five lines of `200` meet ST-136 criterion 5. Then run the read-only check twice, at least one
fetch TTL apart: no `repo` line may fail with `Could not resolve host`. ST-158 criterion 2 (a
write pushes and opens a pull request) is checked against the sandbox in section 4.

## 3. Serve example-workflow (ST-162, #369)

Owner steps, which an agent cannot do:

1. Give the `story-time-mcp` GitHub App access to `Example-Org/example-workflow`:
   Example-Org organization settings, GitHub Apps, `story-time-mcp`, Configure,
   Repository access, add `example-workflow`, Save.
2. In the deployment configuration repository, add this entry to `k8s/story-time/25-configmap.yaml`
   beside the other Example repositories, and name `example-workflow` with the others in
   `docs/story-time.md`:

   ```toml
   [[repo]]
   key = "example-workflow"
   org = "example"
   clone = "https://github.com/Example-Org/example-workflow.git"
   forge = "github"
   default_branch = "main"
   prefixes = ["VW"]
   ```

3. Merge that pull request and restart the pod. The server reads the registry only at start:
   `kubectl -n story-time rollout restart deployment` (the namespace holds only the story server).

Check: `--expect-repo example-workflow` must pass, and its sha must equal
`gh api repos/Example-Org/example-workflow/commits/main --jq .sha`.

## 4. Graph, write and comment tools (ST-137, #303)

Owner steps:

1. Give the `story-time-mcp` App Contents: write, Pull requests: write and Issues: write, and
   accept the new permissions on the Example-Org installation.
2. Create `Example-Org/story-time-sandbox` with `.story-time/settings.json`
   (`{"tracker": "github", "sync": "ask", "backlogDir": "backlog", "prefix": "SB"}`), an open issue with
   one comment, and one story `backlog/SB-001.md` whose `remote` is that issue's number. Add it to the installation and to
   the registry as in section 3, with `prefixes = ["SB"]`, and restart.
3. Give the checker a token whose client has the `read`, `write` and `comment` scopes.

Each check is one JSON-RPC call. This helper prints the structured result:

```sh
mcp() { # mcp <tool> '<arguments as JSON>'
  curl -s https://story.example.com/mcp -H "Authorization: Bearer $STORY_TOKEN" \
    -H 'Content-Type: application/json' \
    -d "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/call\",\"params\":{\"name\":\"$1\",\"arguments\":$2,\"_meta\":{\"io.modelcontextprotocol/protocolVersion\":\"2026-07-28\",\"io.modelcontextprotocol/clientCapabilities\":{}}}}" \
    | jq .result.structuredContent
}
```

| Criterion | Command | Expect |
|---|---|---|
| 1 | `mcp story_graph '{"repository":"example-core","id":"VC-109","direction":"dependents"}'` | the linked VE stories and the synced shas |
| 2 | Stop Neo4j in its container (`kubectl -n story-time exec "$POD" -c neo4j -- neo4j stop`), then the same call and `curl -s -o /dev/null -w '%{http_code}' https://story.example.com/readyz` | `error.code` `graph_unavailable`, and 200. Restart the pod afterwards. |
| 3 | `mcp story_show '{"repository":"story-time-sandbox","id":"SB-001"}'`, then `mcp story_update '{"repository":"story-time-sandbox","id":"SB-001","expected_sha256":"<sha256>","set":{"size":2}}'` | `state` `proposed` and a `pr_url`; the pull request's commit is by the App bot and carries `Requested-by: <client id>` |
| 4 | The same `story_update` again with the old `expected_sha256` | `error.code` `conflict` |
| 5 | `mcp story_comments '{"repository":"story-time-sandbox","id":"SB-001"}'`, then `mcp story_resolve_comment '{"repository":"story-time-sandbox","id":"SB-001","comment_id":<id>,"note":"Checked for ST-137"}'` | one bot reply on the issue, and `story_comments` shows the comment resolved |

Criterion 3 also meets ST-158 criterion 2 once section 2 is done. Close the sandbox pull
request afterwards.

## 5. Grafana log filters (ST-008 criterion 2, #28)

Grafana sign-in needs the admin Secret, which agents may not read. The owner runs
`gh workflow run telemetry-smoke.yml --ref main`, then in Grafana Explore on
the Loki datasource that receives story-time logs, over that run's time range:

- `{service_name="story-time"} | story_operation="show" | story_outcome="failure"`: 1 event
- `{service_name="story-time"} | story_operation="show" | story_outcome="success"`: 2 events

Record the run id and both counts in ST-008's Evidence, tick criterion 2, and accept the story.
ST-009 (metrics) and ST-010 (traces) depend on ST-008 and have no export code yet.

## 6. Cartographer admission (ST-002 criterion 3, #19)

Admission is published by the Cartographer operator, with signing material that agents do not
hold. Follow `docs/cartographer/README.md`, then fill `docs/cartographer/admission-evidence.md`
from the authenticated portfolio: story-time listed under team-teddy, and its admission state.
