//! ST-218: an image given to `story new --image` or to MCP `story_create` is saved beside the
//! story under `<backlogDir>/assets/<ID>/`, linked from an `## Images` section, and shown in the
//! GitHub card that push and export render.

use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    fs,
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, ChildStdout, Command, Output, Stdio},
    sync::atomic::{AtomicUsize, Ordering},
};

static NEXT: AtomicUsize = AtomicUsize::new(0);
const MODERN: &str = "2026-07-28";

const SETTINGS: &str = r#"{
  "tracker": "github",
  "sync": "ask",
  "backlogDir": "backlog",
  "prefix": "ST",
  "github": { "repo": "example/fixture" }
}
"#;

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDRpng-body";
const JPEG: &[u8] = b"\xff\xd8\xff\xe0\0\x10JFIFjpeg-body";
const GIF: &[u8] = b"GIF89a\x01\0\x01\0gif-body";
const WEBP: &[u8] = b"RIFF\x14\0\0\0WEBPVP8 webp-body";
const SVG: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\"><script>alert(1)</script></svg>";
const LIMIT: usize = 5 * 1024 * 1024;

fn base64(bytes: &[u8]) -> String {
    const ABC: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, b)| n | (*b as u32) << (16 - 8 * i));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ABC[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

struct Fixture {
    base: PathBuf,
    root: PathBuf,
}
impl Fixture {
    fn new() -> Self {
        let base = std::env::temp_dir().join(format!(
            "story-images-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let root = base.join("project");
        fs::create_dir_all(root.join("backlog")).unwrap();
        fs::create_dir_all(root.join(".story-time")).unwrap();
        fs::write(root.join(".story-time/settings.json"), SETTINGS).unwrap();
        let base = base.canonicalize().unwrap();
        let root = root.canonicalize().unwrap();
        Self { base, root }
    }
    /// A file outside the project, as a user's screenshot is.
    fn outside(&self, name: &str, bytes: &[u8]) -> String {
        let path = self.base.join("inbox").join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, bytes).unwrap();
        path.to_str().unwrap().to_owned()
    }
    fn write(&self, relative: &str, bytes: &[u8]) {
        let path = self.root.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }
    fn read(&self, relative: &str) -> Vec<u8> {
        fs::read(self.root.join(relative)).unwrap_or_else(|e| panic!("{relative}: {e}"))
    }
    fn text(&self, relative: &str) -> String {
        String::from_utf8(self.read(relative)).unwrap()
    }
    /// Every file and directory under the project, with its bytes.
    fn snapshot(&self) -> BTreeMap<PathBuf, Vec<u8>> {
        fn walk(dir: &Path, into: &mut BTreeMap<PathBuf, Vec<u8>>) {
            for entry in fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    into.insert(path.clone(), Vec::new());
                    walk(&path, into);
                } else {
                    into.insert(path.clone(), fs::read(&path).unwrap());
                }
            }
        }
        let mut files = BTreeMap::new();
        walk(&self.root, &mut files);
        files
    }
    fn story(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_story"))
            .args(args)
            .env_clear()
            .env("PATH", "/nonexistent")
            .env("HOME", &self.base)
            .current_dir(&self.root)
            .output()
            .unwrap()
    }
    fn ok(&self, args: &[&str]) -> String {
        let output = self.story(args);
        assert!(
            output.status.success(),
            "story {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    }
    fn writer(&self) -> Server {
        Server::start(&self.root, &self.base)
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}

struct Server {
    child: Child,
    stdin: Option<ChildStdin>,
    stdout: BufReader<ChildStdout>,
}
impl Server {
    fn start(root: &Path, home: &Path) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_story"))
            .args(["mcp", "--root", root.to_str().unwrap(), "--write"])
            .env_clear()
            .env("PATH", "/nonexistent")
            .env("HOME", home)
            .current_dir(root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let stdin = child.stdin.take();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        Self {
            child,
            stdin,
            stdout,
        }
    }
    fn call(&mut self, name: &str, arguments: Value) -> Value {
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let message = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "tools/call",
            "params": {
                "name": name,
                "arguments": arguments,
                "_meta": {
                    "io.modelcontextprotocol/protocolVersion": MODERN,
                    "io.modelcontextprotocol/clientInfo": {"name": "images-test", "version": "1"},
                    "io.modelcontextprotocol/clientCapabilities": {}
                }
            }
        });
        let stdin = self.stdin.as_mut().unwrap();
        writeln!(stdin, "{message}").unwrap();
        stdin.flush().unwrap();
        let mut line = String::new();
        assert!(
            self.stdout.read_line(&mut line).unwrap() > 0,
            "server closed stdout"
        );
        let response: Value = serde_json::from_str(&line).unwrap();
        assert!(response.get("error").is_none(), "{response}");
        response["result"].clone()
    }
    fn tools(&mut self) -> Vec<Value> {
        let message = json!({
            "jsonrpc": "2.0",
            "id": NEXT.fetch_add(1, Ordering::Relaxed),
            "method": "tools/list",
            "params": {"_meta": {
                "io.modelcontextprotocol/protocolVersion": MODERN,
                "io.modelcontextprotocol/clientInfo": {"name": "images-test", "version": "1"},
                "io.modelcontextprotocol/clientCapabilities": {}
            }}
        });
        let stdin = self.stdin.as_mut().unwrap();
        writeln!(stdin, "{message}").unwrap();
        stdin.flush().unwrap();
        let mut line = String::new();
        self.stdout.read_line(&mut line).unwrap();
        let response: Value = serde_json::from_str(&line).unwrap();
        response["result"]["tools"].as_array().unwrap().clone()
    }
    fn finish(mut self) {
        drop(self.stdin.take());
        let mut rest = String::new();
        let _ = self.stdout.read_to_string(&mut rest);
        let _ = self.child.wait();
    }
}

fn structured(result: &Value) -> &Value {
    assert_eq!(result["isError"], false, "{result}");
    &result["structuredContent"]
}

fn tool_error(result: &Value) -> Value {
    assert_eq!(result["isError"], true, "{result}");
    // ST-236: a refusal carries no structuredContent; its text holds the error.
    assert!(result.get("structuredContent").is_none(), "{result}");
    common::body(result)["error"].clone()
}

// AC1
#[test]
fn story_new_copies_each_image_beside_the_story_and_links_it_in_an_images_section() {
    let fixture = Fixture::new();
    let shot = fixture.outside("Login Screen.png", PNG);
    let mockup = fixture.outside("mockup.jpeg", JPEG);
    let gif = fixture.outside("flow.gif", GIF);
    let webp = fixture.outside("hero.webp", WEBP);
    let out = fixture.ok(&[
        "new",
        "--title",
        "Show the login error",
        "--image",
        &shot,
        "--image",
        &mockup,
        "--image",
        &gif,
        "--image",
        &webp,
    ]);
    assert!(out.starts_with("ST-001 created"), "{out}");

    assert_eq!(
        fixture.read("backlog/assets/ST-001/1-login-screen.png"),
        PNG
    );
    assert_eq!(fixture.read("backlog/assets/ST-001/2-mockup.jpg"), JPEG);
    assert_eq!(fixture.read("backlog/assets/ST-001/3-flow.gif"), GIF);
    assert_eq!(fixture.read("backlog/assets/ST-001/4-hero.webp"), WEBP);
    let story = fixture.text("backlog/ST-001.md");
    assert!(
        story.contains(
            "## Images\n\
             ![Login Screen](assets/ST-001/1-login-screen.png)\n\
             ![mockup](assets/ST-001/2-mockup.jpg)\n\
             ![flow](assets/ST-001/3-flow.gif)\n\
             ![hero](assets/ST-001/4-hero.webp)\n\n## Changelog\n"
        ),
        "{story}"
    );
    // The source files are left where they were.
    assert_eq!(fs::read(&shot).unwrap(), PNG);
}

#[test]
fn story_new_without_an_image_writes_no_images_section_and_no_assets() {
    let fixture = Fixture::new();
    fixture.ok(&["new", "--title", "Plain story"]);
    assert!(!fixture.text("backlog/ST-001.md").contains("## Images"));
    assert!(!fixture.root.join("backlog/assets").exists());
}

// AC3, the CLI path
#[test]
fn story_new_refuses_a_bad_image_and_leaves_the_project_unchanged() {
    let fixture = Fixture::new();
    let png = fixture.outside("ok.png", PNG);
    let svg = fixture.outside("vector.svg", SVG);
    let renamed_svg = fixture.outside("sneaky.png", SVG);
    let big = fixture.outside("huge.png", &[PNG, &vec![0u8; LIMIT]].concat());
    let missing = fixture.base.join("inbox/missing.png");
    let mut eleven = Vec::new();
    for _ in 0..11 {
        eleven.extend(["--image".to_owned(), png.clone()]);
    }
    let cases: Vec<(Vec<String>, &str)> = vec![
        (vec!["--image".into(), svg], "PNG, JPEG, GIF or WebP"),
        (
            vec!["--image".into(), renamed_svg],
            "PNG, JPEG, GIF or WebP",
        ),
        (vec!["--image".into(), big], "5 MiB"),
        (
            vec!["--image".into(), missing.to_str().unwrap().into()],
            "missing.png",
        ),
        (eleven, "at most 10 images"),
    ];
    let before = fixture.snapshot();
    for (extra, cause) in cases {
        let mut args = vec!["new".to_owned(), "--title".into(), "Bad image".into()];
        args.extend(extra.iter().cloned());
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        let output = fixture.story(&refs);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success(), "{extra:?} succeeded");
        assert!(stderr.contains(cause), "{extra:?}: {stderr}");
        assert_eq!(fixture.snapshot(), before, "{extra:?} changed the project");
    }
}

// AC2, the local MCP path
#[test]
fn mcp_story_create_saves_base64_images_like_story_new() {
    let fixture = Fixture::new();
    let mut server = fixture.writer();
    let create = server
        .tools()
        .into_iter()
        .find(|t| t["name"] == "story_create")
        .unwrap();
    let images = &create["inputSchema"]["properties"]["images"];
    assert_eq!(images["type"], "array", "{create}");
    assert_eq!(images["maxItems"], 10);
    assert_eq!(
        images["items"]["required"],
        json!(["name", "data"]),
        "{images}"
    );

    let result = server.call(
        "story_create",
        json!({
            "title": "Fix the chart legend",
            "images": [
                {"name": "legend.png", "mime_type": "image/png", "data": base64(PNG), "alt": "Legend overlaps the axis"},
                {"name": "after", "data": format!("data:image/gif;base64,{}", base64(GIF))}
            ]
        }),
    );
    let created = structured(&result);
    assert_eq!(created["story"]["id"], "ST-001", "{created}");
    assert!(
        created["audit"]["fields"]
            .as_array()
            .unwrap()
            .contains(&json!("images")),
        "{created}"
    );
    server.finish();
    assert_eq!(fixture.read("backlog/assets/ST-001/1-legend.png"), PNG);
    assert_eq!(fixture.read("backlog/assets/ST-001/2-after.gif"), GIF);
    let story = fixture.text("backlog/ST-001.md");
    assert!(
        story.contains(
            "## Images\n\
             ![Legend overlaps the axis](assets/ST-001/1-legend.png)\n\
             ![after](assets/ST-001/2-after.gif)\n"
        ),
        "{story}"
    );
}

// AC3, the MCP path
#[test]
fn mcp_story_create_refuses_a_bad_image_and_writes_nothing() {
    let fixture = Fixture::new();
    let before = fixture.snapshot();
    let mut server = fixture.writer();
    let png = json!({"name": "a.png", "data": base64(PNG)});
    let cases = [
        (json!([{"name": "v.svg", "data": base64(SVG)}]), "/images/0"),
        (
            json!([png, {"name": "b.png", "data": "not base64!"}]),
            "/images/1",
        ),
        (
            json!([{"name": "c.png", "mime_type": "image/jpeg", "data": base64(PNG)}]),
            "/images/0",
        ),
        (json!([{"name": "", "data": base64(PNG)}]), "/images/0"),
    ];
    for (images, pointer) in cases {
        let result = server.call(
            "story_create",
            json!({"title": "Bad image", "images": images}),
        );
        let error = tool_error(&result);
        assert_eq!(error["code"], "invalid_argument", "{images}: {error}");
        assert_eq!(error["details"]["pointer"], pointer, "{images}: {error}");
    }
    let eleven: Vec<Value> = (0..11).map(|_| png.clone()).collect();
    let result = server.call(
        "story_create",
        json!({"title": "Too many", "images": eleven}),
    );
    assert_eq!(tool_error(&result)["code"], "invalid_argument");
    server.finish();
    assert_eq!(fixture.snapshot(), before);
}

// AC4
#[test]
fn github_export_points_each_asset_link_at_the_default_branch() {
    let fixture = Fixture::new();
    let shot = fixture.outside("shot.png", PNG);
    fixture.ok(&["new", "--title", "Exported image", "--image", &shot]);
    let card: Value =
        serde_json::from_str(&fixture.ok(&["export", "ST-001", "--format", "github", "--json"]))
            .unwrap();
    let body = card["body"].as_str().unwrap();
    assert!(
        body.contains(
            "### Images\n![shot](https://github.com/example/fixture/raw/HEAD/backlog/assets/ST-001/1-shot.png)"
        ),
        "{body}"
    );
    assert!(!body.contains("](assets/"), "{body}");
    // The markdown card keeps the link relative to the story file.
    let markdown = fixture.ok(&["export", "ST-001", "--format", "markdown"]);
    assert!(
        markdown.contains("![shot](assets/ST-001/1-shot.png)"),
        "{markdown}"
    );
}

// AC5
#[test]
fn an_assets_directory_is_never_read_as_a_story() {
    let fixture = Fixture::new();
    fixture.write("backlog/assets/ST-007/1-x.png", PNG);
    fixture.write("backlog/assets/ST-007.md", b"not a story");
    let listed: Value = serde_json::from_str(&fixture.ok(&["list", "--json"])).unwrap();
    assert_eq!(listed, json!([]));
    let out = fixture.ok(&["new", "--title", "First"]);
    assert!(out.starts_with("ST-001 created"), "{out}");
    let lint = fixture.story(&["lint", "--json"]);
    let findings: Value = serde_json::from_slice(&lint.stdout).unwrap();
    assert_eq!(
        findings
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f["id"].clone())
            .collect::<Vec<_>>(),
        [json!("ST-001")]
    );
}

// ST-219: `story set --image` on an existing story.

const EXISTING: &str = "---\nid: ST-001\ntitle: Existing\nstatus: draft\ntype: story\ndepends_on: []\ncreated: 2026-11-01\nupdated: 2026-11-01\n---\n\n## Story\nAs a planner, I want a thing, so that it helps.\n\n## Changelog\n- 2026-11-01 created\n";

fn today() -> String {
    chrono::Utc::now().format("%Y-%m-%d").to_string()
}

// ST-219 AC1
#[test]
fn story_set_image_adds_an_images_section_before_the_changelog() {
    let fixture = Fixture::new();
    fixture.write("backlog/ST-001.md", EXISTING.as_bytes());
    let shot = fixture.outside("Shot.png", PNG);
    let out = fixture.ok(&["set", "ST-001", "--image", &shot]);
    assert_eq!(out, "ST-001 updated.\n");
    assert_eq!(fixture.read("backlog/assets/ST-001/1-shot.png"), PNG);
    let story = fixture.text("backlog/ST-001.md");
    assert!(
        story.contains(&format!(
            "## Images\n![Shot](assets/ST-001/1-shot.png)\n\n## Changelog\n- 2026-11-01 created\n- {} added image 1-shot.png\n",
            today()
        )),
        "{story}"
    );
}

// ST-219 AC1
#[test]
fn story_set_image_numbers_after_the_last_image_and_keeps_key_value_pairs() {
    let fixture = Fixture::new();
    fixture.ok(&[
        "new",
        "--title",
        "Has one",
        "--image",
        &fixture.outside("a.png", PNG),
    ]);
    let b = fixture.outside("b.jpg", JPEG);
    let c = fixture.outside("c.gif", GIF);
    fixture.ok(&["set", "ST-001", "size=3", "--image", &b, "--image", &c]);
    assert_eq!(fixture.read("backlog/assets/ST-001/2-b.jpg"), JPEG);
    assert_eq!(fixture.read("backlog/assets/ST-001/3-c.gif"), GIF);
    let story = fixture.text("backlog/ST-001.md");
    assert!(story.contains("size: 3\n"), "{story}");
    assert!(
        story.contains(
            "## Images\n![a](assets/ST-001/1-a.png)\n![b](assets/ST-001/2-b.jpg)\n![c](assets/ST-001/3-c.gif)\n\n## Changelog\n"
        ),
        "{story}"
    );
    assert!(
        story.contains(&format!("- {} set size=3\n", today())),
        "{story}"
    );
    assert!(
        story.contains(&format!("- {} added images 2-b.jpg, 3-c.gif\n", today())),
        "{story}"
    );
}

// ST-219 AC2 and AC3
#[test]
fn story_set_image_refuses_and_changes_nothing() {
    let fixture = Fixture::new();
    fixture.write("backlog/ST-001.md", EXISTING.as_bytes());
    let png = fixture.outside("ok.png", PNG);
    let svg = fixture.outside("v.svg", SVG);
    let big = fixture.outside("huge.png", &[PNG, &vec![0u8; LIMIT]].concat());
    // Ten images already: an eleventh is refused.
    fixture.write(
        "backlog/ST-002.md",
        EXISTING.replace("ST-001", "ST-002").as_bytes(),
    );
    for n in 1..=10 {
        fixture.write(&format!("backlog/assets/ST-002/{n}-x.png"), PNG);
    }
    let cases: Vec<(Vec<&str>, &str)> = vec![
        (vec!["ST-001", "--image", &svg], "PNG, JPEG, GIF or WebP"),
        (vec!["ST-001", "--image", &big], "5 MiB"),
        (vec!["ST-002", "--image", &png], "at most 10 images"),
        (vec!["ST-404", "--image", &png], "ST-404 not found"),
        (
            vec!["ST-001", "status=bogus", "--image", &png],
            "Unknown status",
        ),
        (vec!["ST-001", "status=ready", "--image", &png], "not ready"),
    ];
    let before = fixture.snapshot();
    for (extra, cause) in cases {
        let mut args = vec!["set"];
        args.extend(&extra);
        let output = fixture.story(&args);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success(), "{extra:?} succeeded");
        assert!(stderr.contains(cause), "{extra:?}: {stderr}");
        assert_eq!(fixture.snapshot(), before, "{extra:?} changed the project");
    }
}

mod common;
