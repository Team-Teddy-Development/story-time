//! ST-237: the toil tools of `story mcp`, which read and write the same ledger as `story toil`.

use serde_json::{json, Value};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    path::PathBuf,
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    sync::atomic::{AtomicUsize, Ordering},
};

static NEXT: AtomicUsize = AtomicUsize::new(0);
const URL: &str = "https://example.com/example-org/example-repo/pull/7";

struct Project(PathBuf);
impl Project {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "story-mcp-toil-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join(".story-time")).unwrap();
        fs::create_dir_all(root.join("backlog")).unwrap();
        fs::write(
            root.join(".story-time/settings.json"),
            r#"{"prefix": "ST", "toil": {"threshold": 2}}"#,
        )
        .unwrap();
        Self(root.canonicalize().unwrap())
    }
    fn cli(&self, args: &[&str]) -> Value {
        let out = Command::new(env!("CARGO_BIN_EXE_story"))
            .args(args)
            .current_dir(&self.0)
            .env_clear()
            .env("PATH", "/nonexistent")
            .env("HOME", &self.0)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice(&out.stdout).unwrap()
    }
    fn server(&self, write: bool) -> Server {
        let mut args = vec!["mcp", "--root", self.0.to_str().unwrap()];
        if write {
            args.push("--write");
        }
        let mut child = Command::new(env!("CARGO_BIN_EXE_story"))
            .args(&args)
            .current_dir(&self.0)
            .env_clear()
            .env("PATH", "/nonexistent")
            .env("HOME", &self.0)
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

struct Server {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}
impl Server {
    fn send(&mut self, method: &str, params: Value) -> Value {
        let mut params = params;
        params["_meta"] = json!({
            "io.modelcontextprotocol/protocolVersion": "2026-07-28",
            "io.modelcontextprotocol/clientInfo": {"name": "toil-test", "version": "1"},
            "io.modelcontextprotocol/clientCapabilities": {}
        });
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let message = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        writeln!(self.stdin, "{message}").unwrap();
        self.stdin.flush().unwrap();
        let mut line = String::new();
        self.stdout.read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap()
    }
    fn names(&mut self) -> Vec<String> {
        self.send("tools/list", json!({}))["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap().to_owned())
            .filter(|n| n.starts_with("story_toil"))
            .collect()
    }
    fn call(&mut self, name: &str, arguments: Value) -> Value {
        let response = self.send("tools/call", json!({"name": name, "arguments": arguments}));
        assert!(response.get("error").is_none(), "{response}");
        response["result"].clone()
    }
    fn ok(&mut self, name: &str, arguments: Value) -> Value {
        let result = self.call(name, arguments);
        assert_eq!(result["isError"], false, "{result}");
        result["structuredContent"].clone()
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn read_tools_are_always_listed_and_write_tools_only_under_write() {
    let p = Project::new();
    assert_eq!(
        p.server(false).names(),
        ["story_toil_list", "story_toil_show"]
    );
    assert_eq!(
        p.server(true).names(),
        [
            "story_toil_list",
            "story_toil_show",
            "story_toil_record",
            "story_toil_set"
        ]
    );
}

#[test]
fn record_is_idempotent_per_day_and_context_and_reaches_the_threshold() {
    let p = Project::new();
    let mut server = p.server(true);
    let args = json!({"task": "renumber-ids", "evidence": URL, "date": "2026-12-01", "context": "example-org/a"});
    let first = server.ok("story_toil_record", args.clone());
    let again = server.ok("story_toil_record", args);
    assert_eq!(
        (first["recorded"].clone(), again["recorded"].clone()),
        (json!("new-row"), json!("already-recorded"))
    );
    assert_eq!(again["task"]["count"], 1);
    let second = server.ok(
        "story_toil_record",
        json!({"task": "renumber-ids", "evidence": URL, "date": "2026-12-02", "context": "example-org/a"}),
    );
    assert_eq!(second["needsSpike"], true);
    let listed = server.ok("story_toil_list", json!({}));
    assert_eq!(listed["findings"][0]["rule"], "toil.spike");
    assert_eq!(listed["findings"][0]["task"], "renumber-ids");

    server.ok(
        "story_toil_set",
        json!({"task": "renumber-ids", "no": "cost", "reason": "two minutes a month"}),
    );
    let shown = server.ok("story_toil_show", json!({"task": "renumber-ids"}));
    assert_eq!(shown["task"]["decision"]["reason"], "cost");
    assert_eq!(shown["task"]["needsSpike"], false);
}

#[test]
fn the_tools_return_the_same_ledger_as_the_cli() {
    let p = Project::new();
    p.cli(&[
        "toil",
        "record",
        "flip-status",
        "--evidence",
        URL,
        "--date",
        "2026-12-01",
        "--context",
        "a",
        "--json",
    ]);
    p.cli(&[
        "toil",
        "record",
        "re-register",
        "--evidence",
        URL,
        "--date",
        "2026-12-01",
        "--context",
        "a",
        "--json",
    ]);
    p.cli(&[
        "toil",
        "record",
        "re-register",
        "--evidence",
        URL,
        "--date",
        "2026-12-02",
        "--context",
        "a",
        "--json",
    ]);
    let cli = p.cli(&["toil", "list", "--json"]);
    let mut server = p.server(false);
    let mcp = server.ok("story_toil_list", json!({}));
    for key in ["threshold", "summary", "tasks", "findings"] {
        assert_eq!(mcp[key], cli[key], "{key}");
    }
    let show = server.ok("story_toil_show", json!({"task": "re-register"}));
    assert_eq!(
        show["task"],
        p.cli(&["toil", "show", "re-register", "--json"])["task"]
    );
}

#[test]
fn a_refused_call_is_a_plain_text_error() {
    let p = Project::new();
    let mut server = p.server(true);
    let missing = server.call("story_toil_show", json!({"task": "nope"}));
    assert_eq!(missing["isError"], true);
    assert!(missing.get("structuredContent").is_none(), "{missing}");
    let text: Value =
        serde_json::from_str(missing["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(text["error"]["code"], "toil_not_found");

    let bad = server.call(
        "story_toil_record",
        json!({"task": "Bad Id", "evidence": URL}),
    );
    assert_eq!(bad["isError"], true);
    let text: Value = serde_json::from_str(bad["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(text["error"]["code"], "invalid_value");
    assert!(text["error"]["message"]
        .as_str()
        .unwrap()
        .contains("kebab-case"));
}
