//! ST-236: a refused tool call is a result with `isError` and the refusal as text, and no
//! `structuredContent`. MCP SDK clients such as Cursor's validate any `structuredContent` against
//! the tool's `outputSchema`, error or not; an error object fails that check, and the client then
//! shows only "Tool execution error" in place of the refusal.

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
const APP_MIME: &str = "text/html;profile=mcp-app";

struct Fixture {
    base: PathBuf,
    root: PathBuf,
}
impl Fixture {
    fn new() -> Self {
        let base = std::env::temp_dir().join(format!(
            "story-mcp-errors-{}-{}",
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
            "---\nid: ST-001\ntitle: Show a story as a card\nstatus: review\ntype: story\nsize: 3\ndepends_on: []\ncreated: 2026-12-02\nupdated: 2026-12-02\n---\n\n## Story\nAs a planner, I want a card, so that I can scan a story.\n\n## Acceptance Criteria\n- [x] Given a story, when it is shown, then its title is on the card\n- [ ] Given a story, when it is shown, then its criteria progress is on the card\n",
        )
        .unwrap();
        let root = root.canonicalize().unwrap();
        Self { base, root }
    }
    fn server(&self) -> Server {
        let mut child = Command::new(env!("CARGO_BIN_EXE_story"))
            .args(["mcp", "--root", self.root.to_str().unwrap(), "--write"])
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

fn refusal(result: &Value) -> Value {
    assert_eq!(result["isError"], true, "{result}");
    assert!(
        result.get("structuredContent").is_none(),
        "an error carries structuredContent: {result}"
    );
    let text = result["content"][0]["text"].as_str().unwrap();
    serde_json::from_str::<Value>(text).unwrap()["error"].clone()
}

#[test]
fn a_refused_call_reports_its_refusal_as_text_without_structured_content() {
    let fixture = Fixture::new();
    let mut server = fixture.server();
    let missing = server.modern(
        "tools/call",
        json!({"name": "story_show", "arguments": {"id": "ST-999"}}),
    );
    let error = refusal(&missing["result"]);
    assert_eq!(error["code"], "story_not_found");
    assert_eq!(error["details"]["id"], "ST-999");

    // A stale hash names the hash to send next.
    let stale = server.modern(
        "tools/call",
        json!({"name": "story_accept", "arguments": {
            "id": "ST-001",
            "evidence": [{"criterion": 1, "evidence": "PR #1"}, {"criterion": 2, "evidence": "PR #1"}],
            "expected_sha256": "0".repeat(64),
        }}),
    );
    let error = refusal(&stale["result"]);
    assert_eq!(error["code"], "conflict");
    assert!(error["details"]["current_sha256"]
        .as_str()
        .is_some_and(|s| s.len() == 64));

    // A story in the wrong state is refused with the state it is in.
    let shown = server.modern(
        "tools/call",
        json!({"name": "story_show", "arguments": {"id": "ST-001"}}),
    );
    let current = shown["result"]["structuredContent"]["sha256"].clone();
    let review = server.modern(
        "tools/call",
        json!({"name": "story_accept", "arguments": {
            "id": "ST-001",
            "evidence": [{"criterion": 1, "evidence": "PR #1"}, {"criterion": 2, "evidence": "PR #1"}],
            "expected_sha256": current,
        }}),
    );
    let error = refusal(&review["result"]);
    assert_eq!(error["code"], "lifecycle_refused");
    let message = error["message"].as_str().unwrap();
    assert!(
        message.contains("ST-001") && message.contains("review"),
        "{message}"
    );
}

#[test]
fn a_legacy_refusal_is_text_too_and_a_success_keeps_its_structured_content() {
    let fixture = Fixture::new();
    let mut server = fixture.server();
    server.send(
        "initialize",
        json!({"protocolVersion": LEGACY, "capabilities": {}, "clientInfo": {"name": "legacy", "version": "1"}}),
    );
    let missing = server.send(
        "tools/call",
        json!({"name": "story_show", "arguments": {"id": "ST-999"}}),
    );
    assert_eq!(refusal(&missing["result"])["code"], "story_not_found");
    let shown = server.send(
        "tools/call",
        json!({"name": "story_show", "arguments": {"id": "ST-001"}}),
    );
    assert_eq!(shown["result"]["isError"], false);
    assert_eq!(shown["result"]["structuredContent"]["id"], "ST-001");
}
