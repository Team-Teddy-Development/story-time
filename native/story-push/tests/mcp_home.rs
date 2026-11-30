//! The home tools of `story mcp --http --registry` when the registry names a home repository:
//! `home_repos`, `home_card` and `home_drift` read its `repos.toml` and the registered
//! repositories from the server's clones of local upstream repositories.

use reqwest::blocking::Client;
use serde_json::{json, Value};
use std::{
    fs,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    time::Duration,
};

static NEXT: AtomicUsize = AtomicUsize::new(0);
const READER: &str = "reader-token-0123456789abcdef";

fn sha256(bytes: &[u8]) -> String {
    ring::digest::digest(&ring::digest::SHA256, bytes)
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn settings(prefix: &str) -> String {
    format!(
        r#"{{"tracker": "files", "sync": "off", "backlogDir": "backlog", "prefix": "{prefix}"}}"#
    )
}

const MANIFEST: &str = r#"# The org's repositories.
[[repo]]
key = "home"
purpose = "The home of the org."
owns = ["repos.toml"]
does_not_own = ["none"]
story_prefixes = ["HM"]
status = "active"

[[repo]]
key = "core"
purpose = "The backend."
owns = [
  "Every API.",
]
does_not_own = ["The UI; web owns it."]
story_prefixes = ["VC"]
status = "active"
hand_deploy = true

[[repo]]
key = "web"
purpose = "The UI."
owns = ["The UI."]
does_not_own = ["APIs; core owns them."]
story_prefixes = ["VE", "VW"]
status = "building"

[[repo]]
key = "gone"
purpose = "Not registered yet."
owns = ["none"]
does_not_own = ["none"]
story_prefixes = ["GN"]
status = "active"

[[repo]]
key = "old"
purpose = "Retired."
owns = ["none"]
does_not_own = ["none"]
story_prefixes = ["OL"]
status = "archived"
"#;

struct Fixture {
    base: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let base = std::env::temp_dir().join(format!(
            "story-mcp-home-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&base).unwrap();
        let fixture = Self {
            base: base.canonicalize().unwrap(),
        };
        for (name, prefix) in [
            ("home", "HM"),
            ("core", "VC"),
            ("web", "XX"),
            ("stray", "SY"),
        ] {
            fs::create_dir_all(fixture.upstream(name)).unwrap();
            fixture.git(name, &["init", "-q", "-b", "main"]);
            fixture.write(name, ".story-time/settings.json", &settings(prefix));
        }
        fixture.write("home", "repos.toml", MANIFEST);
        let pinned = fixture.commit("home", "first");
        fixture.write("home", "README.md", "home\n");
        fixture.commit("home", "second");

        let card = "core card\n";
        fixture.write("core", ".claude/home/card.md", card);
        fixture.write(
            "core",
            ".claude/home/manifest.json",
            &json!({"home_commit": pinned, "files": {"card.md": sha256(card.as_bytes())}})
                .to_string(),
        );
        fixture.commit("core", "first");

        fixture.write("web", ".claude/home/card.md", "edited by hand\n");
        fixture.write(
            "web",
            ".claude/home/manifest.json",
            &json!({"home_commit": fixture.head("home"), "files": {
                "card.md": sha256(b"web card\n"),
                "core.md": sha256(b"core rules\n"),
            }})
            .to_string(),
        );
        fixture.commit("web", "first");
        fixture.commit("stray", "first");
        fs::write(
            fixture.base.join("clients.toml"),
            format!(
                "[[client]]\nid = \"reader\"\ntoken_sha256 = \"{}\"\nscopes = [\"read\"]\n",
                sha256(READER.as_bytes())
            ),
        )
        .unwrap();
        fixture
    }

    fn upstream(&self, name: &str) -> PathBuf {
        self.base.join("up").join(name)
    }

    fn write(&self, name: &str, relative: &str, text: &str) {
        let path = self.upstream(name).join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn git(&self, name: &str, args: &[&str]) -> String {
        let output = Command::new("git")
            .args(["-c", "commit.gpgsign=false", "-c", "user.name=Fixture"])
            .args(["-c", "user.email=fixture@example.invalid"])
            .args(args)
            .current_dir(self.upstream(name))
            .env("HOME", &self.base)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    }

    fn commit(&self, name: &str, message: &str) -> String {
        self.git(name, &["add", "-A"]);
        self.git(name, &["commit", "-q", "-m", message]);
        self.head(name)
    }

    fn head(&self, name: &str) -> String {
        self.git(name, &["rev-parse", "HEAD"])
    }

    /// A registry of the four upstream repositories, with `top` written above them.
    fn registry(&self, top: &str) -> PathBuf {
        let mut text = format!("{top}org = \"fixture\"\nfetch_ttl_seconds = 3\n");
        for (key, prefixes) in [
            ("home", "\"HM\""),
            ("core", "\"VC\""),
            ("web", "\"VE\""),
            ("stray", "\"SY\""),
        ] {
            text.push_str(&format!(
                "\n[[repo]]\nkey = \"{key}\"\nclone = \"file://{}\"\nforge = \"github\"\nprefixes = [{prefixes}]\n",
                self.upstream(key).display()
            ));
        }
        let path = self.base.join("registry.toml");
        fs::write(&path, text).unwrap();
        path
    }

    fn serve(&self, registry: &Path) -> Server {
        let mut child = Command::new(env!("CARGO_BIN_EXE_story"))
            .arg("mcp")
            .args(["--http", "127.0.0.1:0", "--registry"])
            .arg(registry)
            .arg("--data")
            .arg(self.base.join("data"))
            .arg("--clients")
            .arg(self.base.join("clients.toml"))
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", &self.base)
            .current_dir(&self.base)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let stderr = BufReader::new(child.stderr.take().unwrap());
        let (found, address) = mpsc::channel();
        std::thread::spawn(move || {
            for line in stderr.lines().map_while(Result::ok) {
                if let Some(address) = line.strip_prefix("listening on ") {
                    let _ = found.send(address.to_owned());
                }
            }
        });
        let address = address
            .recv_timeout(Duration::from_secs(20))
            .expect("listening line");
        Server {
            child,
            url: format!("http://{address}/mcp"),
            client: Client::builder()
                .timeout(Duration::from_secs(60))
                .build()
                .unwrap(),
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
    url: String,
    client: Client,
}

impl Server {
    fn rpc(&self, method: &str, mut params: Value) -> Value {
        params["_meta"] = json!({
            "io.modelcontextprotocol/protocolVersion": "2026-07-28",
            "io.modelcontextprotocol/clientCapabilities": {}
        });
        let message = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
        let reply: Value = self
            .client
            .post(&self.url)
            .bearer_auth(READER)
            .header("Content-Type", "application/json")
            .body(message.to_string())
            .send()
            .unwrap()
            .json()
            .unwrap();
        assert!(reply.get("error").is_none(), "{reply}");
        reply["result"].clone()
    }

    fn call(&self, name: &str, arguments: Value) -> Value {
        self.rpc("tools/call", json!({"name": name, "arguments": arguments}))["structuredContent"]
            .clone()
    }

    fn tool_names(&self) -> Vec<String> {
        self.rpc("tools/list", json!({}))["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|tool| tool["name"].as_str().unwrap().to_owned())
            .filter(|name| name.starts_with("home_"))
            .collect()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn home_tools_exist_only_when_the_registry_names_a_home() {
    let fixture = Fixture::new();
    assert!(fixture.serve(&fixture.registry("")).tool_names().is_empty());
    let server = fixture.serve(&fixture.registry("home = \"home\"\n"));
    assert_eq!(
        server.tool_names(),
        ["home_repos", "home_card", "home_drift"]
    );
}

#[test]
fn home_repos_lists_every_card_with_its_summary_fields() {
    let fixture = Fixture::new();
    let server = fixture.serve(&fixture.registry("home = \"home\"\n"));
    let listed = server.call("home_repos", json!({}));
    assert_eq!(listed["home"], "home");
    assert_eq!(listed["sha"], fixture.head("home"));
    assert_eq!(
        listed["repositories"][1],
        json!({
            "key": "core",
            "purpose": "The backend.",
            "owns": ["Every API."],
            "does_not_own": ["The UI; web owns it."],
            "story_prefixes": ["VC"],
            "status": "active",
        })
    );
    let keys: Vec<&str> = listed["repositories"]
        .as_array()
        .unwrap()
        .iter()
        .map(|card| card["key"].as_str().unwrap())
        .collect();
    assert_eq!(keys, ["home", "core", "web", "gone", "old"]);
}

#[test]
fn home_card_returns_every_field_and_refuses_an_unknown_key() {
    let fixture = Fixture::new();
    let server = fixture.serve(&fixture.registry("home = \"home\"\n"));
    let shown = server.call("home_card", json!({"repository": "core"}));
    assert_eq!(shown["card"]["hand_deploy"], true);
    assert_eq!(shown["card"]["story_prefixes"], json!(["VC"]));
    let missing = server.call("home_card", json!({"repository": "nope"}));
    assert_eq!(missing["error"]["code"], "not_in_manifest");
    let unnamed = server.call("home_card", json!({}));
    assert_eq!(unnamed["error"]["code"], "invalid_argument");
}

#[test]
fn home_drift_reports_registry_settings_bundle_and_pin_drift() {
    let fixture = Fixture::new();
    let server =
        fixture.serve(&fixture.registry("home = \"home\"\nhome_bundle = \".claude/home\"\n"));
    let drift = server.call("home_drift", json!({}));
    let findings: Vec<(String, String)> = drift["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| {
            (
                f["repository"].as_str().unwrap().into(),
                f["check"].as_str().unwrap().into(),
            )
        })
        .collect();
    let expected: Vec<(String, String)> = [
        ("web", "prefix_mismatch"),
        ("gone", "not_registered"),
        ("stray", "not_in_manifest"),
        ("core", "pin_behind"),
        ("web", "settings_prefix"),
        ("web", "bundle_modified"),
        ("web", "bundle_file_missing"),
    ]
    .iter()
    .map(|(r, c)| ((*r).into(), (*c).into()))
    .collect();
    assert_eq!(findings, expected, "{drift}");
    assert_eq!(
        drift["findings"][3]["message"],
        "its bundle is 1 home commits behind home"
    );
    assert_eq!(drift["repositories"][1]["key"], "core");
    assert_eq!(drift["repositories"][1]["behind"], 1);
    assert_eq!(drift["repositories"][2]["behind"], 0);
    assert_eq!(drift["repositories"][0]["home_commit"], Value::Null);
    assert_eq!(drift["skipped"], json!([]));
}

#[test]
fn home_drift_without_a_bundle_checks_registry_and_settings_only() {
    let fixture = Fixture::new();
    let server = fixture.serve(&fixture.registry("home = \"home\"\n"));
    let drift = server.call("home_drift", json!({}));
    let checks: Vec<&str> = drift["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["check"].as_str().unwrap())
        .collect();
    assert_eq!(
        checks,
        [
            "prefix_mismatch",
            "not_registered",
            "not_in_manifest",
            "settings_prefix"
        ]
    );
}

#[test]
fn a_registry_whose_home_is_not_registered_is_refused_at_start() {
    let fixture = Fixture::new();
    let output = Command::new(env!("CARGO_BIN_EXE_story"))
        .args(["mcp", "--http", "127.0.0.1:0", "--registry"])
        .arg(fixture.registry("home = \"elsewhere\"\n"))
        .arg("--clients")
        .arg(fixture.base.join("clients.toml"))
        .arg("--data")
        .arg(fixture.base.join("data"))
        .env("HOME", &fixture.base)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("home must be the key of a [[repo]]"));
}
