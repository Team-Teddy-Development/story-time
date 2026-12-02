//! ST-233 spike: `story mcp` offers interactive views through the MCP Apps extension
//! (`io.modelcontextprotocol/ui`). A tool names its view in `_meta.ui.resourceUri`; the view is
//! a `ui://` resource of MIME type `text/html;profile=mcp-app` that a host such as Claude renders
//! in a sandboxed iframe and feeds the tool result. A host without the extension ignores the
//! `_meta` and still gets the same text and structured content.

use serde_json::{json, Value};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    path::PathBuf,
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    sync::atomic::{AtomicUsize, Ordering},
};

static NEXT: AtomicUsize = AtomicUsize::new(0);
const MODERN: &str = "2026-07-28";
const LEGACY: &str = "2025-11-25";
const CARD: &str = "ui://story-time/story-card.html";
const APP_MIME: &str = "text/html;profile=mcp-app";

struct Fixture {
    base: PathBuf,
    root: PathBuf,
}
impl Fixture {
    fn new() -> Self {
        let base = std::env::temp_dir().join(format!(
            "story-mcp-apps-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let root = base.join("fixture");
        fs::create_dir_all(root.join("backlog")).unwrap();
        fs::create_dir_all(root.join(".story-time")).unwrap();
        fs::write(
            root.join(".story-time/settings.json"),
            r#"{"tracker": "files", "sync": "off", "backlogDir": "backlog", "prefix": "ST"}"#,
        )
        .unwrap();
        fs::write(
            root.join("backlog/ST-001.md"),
            "---\nid: ST-001\ntitle: Show a story as a card\nstatus: ready\ntype: story\nsize: 3\ndepends_on: []\ncreated: 2026-12-02\nupdated: 2026-12-02\n---\n\n## Story\nAs a planner, I want a card, so that I can scan a story.\n\n## Acceptance Criteria\n- [x] Given a story, when it is shown, then its title is on the card\n- [ ] Given a story, when it is shown, then its criteria progress is on the card\n",
        )
        .unwrap();
        let root = root.canonicalize().unwrap();
        Self { base, root }
    }
    fn server(&self) -> Server {
        let mut child = Command::new(env!("CARGO_BIN_EXE_story"))
            .args(["mcp", "--root", self.root.to_str().unwrap()])
            .env_clear()
            .env("PATH", "/nonexistent")
            .env("HOME", &self.base)
            .current_dir(&self.root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let stdin = child.stdin.take().unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        Server {
            child,
            stdin,
            stdout,
        }
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}

struct Server {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}
impl Server {
    fn send(&mut self, method: &str, params: Value) -> Value {
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let message = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        writeln!(self.stdin, "{message}").unwrap();
        self.stdin.flush().unwrap();
        let mut line = String::new();
        self.stdout.read_line(&mut line).unwrap();
        let response: Value = serde_json::from_str(&line).unwrap_or_else(|e| panic!("{e}: {line}"));
        assert_eq!(response["id"], id, "{response}");
        response
    }
    fn modern(&mut self, method: &str, mut params: Value) -> Value {
        params.as_object_mut().unwrap().insert(
            "_meta".into(),
            json!({
                "io.modelcontextprotocol/protocolVersion": MODERN,
                "io.modelcontextprotocol/clientInfo": {"name": "apps-test", "version": "1"},
                "io.modelcontextprotocol/clientCapabilities": {
                    "extensions": {"io.modelcontextprotocol/ui": {"mimeTypes": [APP_MIME]}}
                }
            }),
        );
        self.send(method, params)
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn card_html(server: &mut Server) -> String {
    let read = server.modern("resources/read", json!({"uri": CARD}));
    read["result"]["contents"][0]["text"]
        .as_str()
        .unwrap_or_else(|| panic!("{read}"))
        .to_owned()
}

#[test]
fn story_show_names_its_card_view_and_no_other_tool_names_one() {
    let fixture = Fixture::new();
    let mut server = fixture.server();
    let tools = server.modern("tools/list", json!({}));
    let tools = tools["result"]["tools"].as_array().unwrap();
    for tool in tools {
        let name = tool["name"].as_str().unwrap();
        if name == "story_show" {
            assert_eq!(tool["_meta"]["ui"]["resourceUri"], CARD, "{tool}");
            // The flat key of the first MCP Apps drafts, which some hosts still read.
            assert_eq!(tool["_meta"]["ui/resourceUri"], CARD, "{tool}");
            // The model calls it, and so does the card, for a dependency.
            assert_eq!(tool["_meta"]["ui"]["visibility"], json!(["model", "app"]));
        } else {
            assert!(tool.get("_meta").is_none(), "{name} names a view: {tool}");
        }
    }
}

#[test]
fn the_server_declares_resources_and_lists_each_view_as_an_mcp_app() {
    let fixture = Fixture::new();
    let mut server = fixture.server();
    let discover = server.modern("server/discover", json!({}));
    assert_eq!(
        discover["result"]["capabilities"],
        json!({
            "tools": {"listChanged": false},
            "resources": {"listChanged": false},
            "extensions": {"io.modelcontextprotocol/ui": {}}
        })
    );
    let listed = server.modern("resources/list", json!({}));
    assert_eq!(listed["result"]["resultType"], "complete", "{listed}");
    let resources = listed["result"]["resources"].as_array().unwrap();
    assert_eq!(resources.len(), 1, "{listed}");
    assert_eq!(resources[0]["uri"], CARD);
    assert_eq!(resources[0]["mimeType"], APP_MIME);
    assert!(resources[0]["name"].as_str().is_some_and(|n| !n.is_empty()));
    let templates = server.modern("resources/templates/list", json!({}));
    assert_eq!(
        templates["result"]["resourceTemplates"],
        json!([]),
        "{templates}"
    );
}

#[test]
fn resources_read_returns_a_self_contained_card_that_speaks_the_apps_handshake() {
    let fixture = Fixture::new();
    let mut server = fixture.server();
    let read = server.modern("resources/read", json!({"uri": CARD}));
    let content = &read["result"]["contents"][0];
    assert_eq!(content["uri"], CARD, "{read}");
    assert_eq!(content["mimeType"], APP_MIME);
    assert_eq!(content["_meta"]["ui"]["prefersBorder"], true);
    // No network: the card asks the host for no connect or resource domains.
    assert_eq!(content["_meta"]["ui"]["csp"]["connectDomains"], json!([]));
    assert_eq!(content["_meta"]["ui"]["csp"]["resourceDomains"], json!([]));

    let html = card_html(&mut server);
    assert!(html.starts_with("<!doctype html>"), "{}", &html[..40]);
    for handshake in [
        "ui/initialize",
        "ui/notifications/initialized",
        "ui/notifications/tool-result",
        "ui/notifications/host-context-changed",
        "ui/notifications/size-changed",
    ] {
        assert!(html.contains(handshake), "card lacks {handshake}");
    }
    // Self-contained: nothing loads from outside the document.
    for outside in [
        "<script src",
        "<link",
        "http://",
        "https://",
        "@import",
        "fetch(",
    ] {
        assert!(
            !html.contains(outside),
            "card loads from outside: {outside}"
        );
    }
    // Story text is untrusted: the card writes it only as text, never as markup.
    for sink in [
        "innerHTML",
        "outerHTML",
        "insertAdjacentHTML",
        "document.write",
        "eval(",
    ] {
        assert!(!html.contains(sink), "card uses the HTML sink {sink}");
    }
}

#[test]
fn an_unknown_view_is_resource_not_found_and_a_missing_uri_is_invalid() {
    let fixture = Fixture::new();
    let mut server = fixture.server();
    let unknown = server.modern(
        "resources/read",
        json!({"uri": "ui://story-time/nope.html"}),
    );
    assert_eq!(unknown["error"]["code"], -32002, "{unknown}");
    assert_eq!(unknown["error"]["data"]["uri"], "ui://story-time/nope.html");
    let missing = server.modern("resources/read", json!({}));
    assert_eq!(missing["error"]["code"], -32602, "{missing}");
    let subscribe = server.modern("resources/subscribe", json!({"uri": CARD}));
    assert_eq!(subscribe["error"]["code"], -32601, "{subscribe}");
}

#[test]
fn a_legacy_client_gets_the_same_views_and_story_show_still_returns_its_json() {
    let fixture = Fixture::new();
    let mut server = fixture.server();
    let init = server.send(
        "initialize",
        json!({"protocolVersion": LEGACY, "capabilities": {}, "clientInfo": {"name": "legacy", "version": "1"}}),
    );
    assert_eq!(
        init["result"]["capabilities"],
        json!({
            "tools": {"listChanged": false},
            "resources": {"listChanged": false},
            "extensions": {"io.modelcontextprotocol/ui": {}}
        })
    );
    let listed = server.send("resources/list", json!({}));
    assert_eq!(listed["result"]["resources"][0]["uri"], CARD, "{listed}");
    assert!(listed["result"].get("resultType").is_none());
    let read = server.send("resources/read", json!({"uri": CARD}));
    assert_eq!(
        read["result"]["contents"][0]["mimeType"], APP_MIME,
        "{read}"
    );
    // The view adds to the result; it does not replace the JSON a host without apps reads.
    let shown = server.send(
        "tools/call",
        json!({"name": "story_show", "arguments": {"id": "ST-001"}}),
    );
    assert_eq!(
        shown["result"]["structuredContent"]["id"], "ST-001",
        "{shown}"
    );
    assert_eq!(shown["result"]["content"][0]["type"], "text");
}

#[test]
fn a_story_show_result_names_its_card_and_other_results_name_none() {
    let fixture = Fixture::new();
    let mut server = fixture.server();
    // Claude Desktop binds a result to its view from the result's own `_meta` too; the
    // structured content stays the story alone.
    let shown = server.modern(
        "tools/call",
        json!({"name": "story_show", "arguments": {"id": "ST-001"}}),
    );
    let result = &shown["result"];
    assert_eq!(result["_meta"]["ui"]["resourceUri"], CARD, "{shown}");
    assert_eq!(result["_meta"]["ui/resourceUri"], CARD, "{shown}");
    assert!(
        result["structuredContent"].get("_meta").is_none(),
        "{shown}"
    );
    // The modern era's own `_meta` entry stays beside the view's.
    assert_eq!(
        result["_meta"]["io.modelcontextprotocol/serverInfo"]["name"],
        "story-time"
    );
    let missing = server.modern(
        "tools/call",
        json!({"name": "story_show", "arguments": {"id": "ST-999"}}),
    );
    assert_eq!(missing["result"]["isError"], true, "{missing}");
    assert!(missing["result"]["_meta"].get("ui").is_none(), "{missing}");
    let listed = server.modern("tools/call", json!({"name": "story_list", "arguments": {}}));
    assert!(listed["result"]["_meta"].get("ui").is_none(), "{listed}");
}

#[test]
fn a_legacy_story_show_result_names_its_card_too() {
    let fixture = Fixture::new();
    let mut server = fixture.server();
    server.send(
        "initialize",
        json!({"protocolVersion": LEGACY, "capabilities": {}, "clientInfo": {"name": "legacy", "version": "1"}}),
    );
    let shown = server.send(
        "tools/call",
        json!({"name": "story_show", "arguments": {"id": "ST-001"}}),
    );
    assert_eq!(
        shown["result"]["_meta"],
        json!({"ui": {"resourceUri": CARD}, "ui/resourceUri": CARD}),
        "{shown}"
    );
}
