//! ST-219: a re-push of an unchanged card makes no tracker call and no card edit.
use super::{config::Flags, execute, fingerprint::Fingerprint, gateway::Remote, plans, summary};
use super::{Context, Tracker};
use serde_json::{json, Value};
use std::{fs, path::PathBuf};

/// Records every tracker call; never fails.
#[derive(Default)]
struct Recorder {
    calls: Vec<String>,
}
impl Tracker for Recorder {
    fn find(&mut self, s: &Value) -> Result<Option<Remote>, String> {
        self.calls
            .push(format!("find {}", s["id"].as_str().unwrap()));
        Ok(None)
    }
    fn create(&mut self, s: &Value) -> Result<Remote, String> {
        self.calls
            .push(format!("create {}", s["id"].as_str().unwrap()));
        Ok(Remote {
            remote_id: "41".into(),
            url: "https://github.com/acme/shop/issues/41".into(),
        })
    }
    fn update(&mut self, s: &Value) -> Result<Remote, String> {
        self.calls
            .push(format!("update {}", s["id"].as_str().unwrap()));
        Ok(Remote {
            remote_id: s["remote"].to_string(),
            url: format!("https://github.com/acme/shop/issues/{}", s["remote"]),
        })
    }
    fn remove(&mut self, id: &str) -> Result<(), String> {
        self.calls.push(format!("remove {id}"));
        Ok(())
    }
}

struct Backlog(PathBuf);
impl Backlog {
    fn new(name: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("story-idempotent-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
    fn ctx(&self) -> Context {
        Context {
            config: json!({"tracker":"github","github":{"repo":"acme/shop"}}),
            root: self.0.clone(),
            dir: self.0.clone(),
        }
    }
    fn write(&self, id: &str, remote: Option<u64>, story: &str) {
        let mut v = json!({
            "id": id, "title": "Checkout", "status": "ready", "type": "story",
            "created": "2026-11-01", "updated": "2026-11-01",
            "sections": {"Story": story, "Changelog": "- 2026-11-01 created"}
        });
        if let Some(n) = remote {
            v["remote"] = json!(n);
            v["remote_url"] = json!(format!("https://github.com/acme/shop/issues/{n}"));
        }
        fs::write(self.path(id), crate::story::serialize(&v).unwrap()).unwrap();
    }
    fn path(&self, id: &str) -> PathBuf {
        self.0.join(format!("{id}.md"))
    }
    fn read(&self, id: &str) -> String {
        fs::read_to_string(self.path(id)).unwrap()
    }
    /// One real push of `args` against a fresh recorder: (tracker calls, result).
    fn push(&self, args: &[&str]) -> (Vec<String>, Value) {
        let ctx = self.ctx();
        let flags = Flags::parse(&args.iter().map(|a| a.to_string()).collect::<Vec<_>>()).unwrap();
        let plan = plans(&ctx, &flags).unwrap();
        let mut tracker = Recorder::default();
        let fingerprint = Fingerprint::new(&ctx.config);
        let result = execute(&plan, &mut tracker, "2026-11-30", &fingerprint).unwrap();
        (tracker.calls, result)
    }
    fn plan(&self, args: &[&str]) -> Value {
        let flags = Flags::parse(&args.iter().map(|a| a.to_string()).collect::<Vec<_>>()).unwrap();
        summary(&plans(&self.ctx(), &flags).unwrap())
    }
}
impl Drop for Backlog {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn idempotent_repush_of_an_unchanged_linked_card_makes_no_call_and_no_edit() {
    let b = Backlog::new("unchanged");
    b.write("ST-001", Some(7), "As a buyer, I want to pay.");
    let (calls, _) = b.push(&["--all"]);
    assert_eq!(
        calls,
        vec!["update ST-001"],
        "the first push syncs a card with no hash"
    );
    let after_first = b.read("ST-001");
    let (calls, result) = b.push(&["--all"]);
    assert!(
        calls.is_empty(),
        "unchanged card called the tracker: {calls:?}"
    );
    assert_eq!(b.read("ST-001"), after_first, "unchanged card was edited");
    assert_eq!(result["unchanged"], json!(["ST-001"]), "{result}");
    assert_eq!(result["pushed"], json!([]), "{result}");
    // By explicit ID too.
    let (calls, _) = b.push(&["ST-001"]);
    assert!(calls.is_empty(), "{calls:?}");
    assert_eq!(b.read("ST-001"), after_first);
}

#[test]
fn idempotent_update_records_only_the_hash_with_no_changelog_line_or_date_bump() {
    let b = Backlog::new("update-writeback");
    b.write("ST-001", Some(7), "As a buyer, I want to pay.");
    let before = b.read("ST-001");
    let (calls, _) = b.push(&["ST-001"]);
    assert_eq!(calls, vec!["update ST-001"]);
    let after = b.read("ST-001");
    assert!(!after.contains("updated tracker item"), "{after}");
    assert!(
        after.contains("updated: 2026-11-01"),
        "date bumped: {after}"
    );
    let added: Vec<&str> = after
        .lines()
        .filter(|l| !before.lines().any(|b| b == *l))
        .collect();
    assert_eq!(added.len(), 1, "only the hash line is new: {added:?}");
    assert!(added[0].starts_with("tracker_hash: "), "{added:?}");
}

#[test]
fn idempotent_a_changed_card_is_updated_once_and_rehashed() {
    let b = Backlog::new("changed");
    b.write("ST-001", Some(7), "As a buyer, I want to pay.");
    b.push(&["ST-001"]);
    let first = b.read("ST-001");
    let edited = first.replace("I want to pay.", "I want to pay by card.");
    fs::write(b.path("ST-001"), &edited).unwrap();
    let (calls, _) = b.push(&["ST-001"]);
    assert_eq!(calls, vec!["update ST-001"]);
    let second = b.read("ST-001");
    assert_ne!(second, edited, "the new hash is recorded");
    let (calls, _) = b.push(&["ST-001"]);
    assert!(calls.is_empty(), "{calls:?}");
}

#[test]
fn idempotent_a_created_card_is_not_pushed_again() {
    let b = Backlog::new("create");
    b.write("ST-002", None, "As a buyer, I want a receipt.");
    let (calls, _) = b.push(&["ST-002"]);
    assert_eq!(calls, vec!["create ST-002"]);
    let created = b.read("ST-002");
    assert!(created.contains("pushed to tracker as 41"), "{created}");
    assert!(created.contains("tracker_hash: "), "{created}");
    let (calls, _) = b.push(&["ST-002"]);
    assert!(calls.is_empty(), "{calls:?}");
    assert_eq!(b.read("ST-002"), created);
}

#[test]
fn idempotent_force_updates_an_unchanged_card() {
    let b = Backlog::new("force");
    b.write("ST-001", Some(7), "As a buyer, I want to pay.");
    b.push(&["ST-001"]);
    let synced = b.read("ST-001");
    let (calls, _) = b.push(&["ST-001", "--force"]);
    assert_eq!(calls, vec!["update ST-001"]);
    assert_eq!(b.read("ST-001"), synced, "the hash is already current");
}

#[test]
fn idempotent_dry_run_plans_unchanged() {
    let b = Backlog::new("dry");
    b.write("ST-001", Some(7), "As a buyer, I want to pay.");
    assert_eq!(b.plan(&["--all"])[0]["action"], "update");
    b.push(&["--all"]);
    assert_eq!(b.plan(&["--all"])[0]["action"], "unchanged");
    assert_eq!(b.plan(&["--all", "--force"])[0]["action"], "update");
}

#[test]
fn idempotent_fingerprint_ignores_push_bookkeeping_only() {
    let config = json!({"tracker":"github","github":{"repo":"acme/shop"}});
    let f = Fingerprint::new(&config);
    let base = json!({"id":"ST-001","title":"T","status":"ready","type":"story","remote":7,
        "remote_url":"u","updated":"2026-11-01","sections":{"Story":"s","Changelog":"- a"}});
    let h = f.of(&base).unwrap();
    let mut bookkeeping = base.clone();
    bookkeeping["remote_url"] = json!("other");
    bookkeeping["updated"] = json!("2026-11-30");
    bookkeeping["tracker_hash"] = json!("x");
    bookkeeping["sections"]["Changelog"] = json!("- a\n- b updated tracker item 7");
    assert_eq!(f.of(&bookkeeping).unwrap(), h);
    for (key, value) in [
        ("status", json!("done")),
        ("title", json!("U")),
        ("remote", json!(8)),
    ] {
        let mut changed = base.clone();
        changed[key] = value;
        assert_ne!(f.of(&changed).unwrap(), h, "{key} must change the hash");
    }
    let mut body = base.clone();
    body["sections"]["Story"] = json!("s2");
    assert_ne!(f.of(&body).unwrap(), h);
}
