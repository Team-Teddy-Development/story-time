//! The home tools of a server whose registry names a home repository: `home_repos` and
//! `home_card` read the `[[repo]]` cards of its `repos.toml`, and `home_drift` checks the
//! registry and every registered repository against them. They read the default branch of each
//! repository through the server's clones, so an agent needs no checkout.

use super::{
    fail, object, refused, texts, with_redactions, Server, Tool, ToolError, READ, REPOSITORY,
};
use crate::{adoption::sha, config, toml_subset};
use serde_json::{json, Map, Value};
use std::collections::BTreeSet;

const MANIFEST: &str = "repos.toml";
/// The card fields `home_repos` lists. `home_card` returns every field.
const SUMMARY: [&str; 5] = [
    "purpose",
    "owns",
    "does_not_own",
    "story_prefixes",
    "status",
];
const CHECKS: [&str; 11] = [
    "repository_unreadable",
    "not_registered",
    "not_in_manifest",
    "prefix_mismatch",
    "settings_missing",
    "settings_prefix",
    "bundle_missing",
    "bundle_invalid",
    "bundle_file_missing",
    "bundle_modified",
    "pin_behind",
];

/// The cards of the home manifest at the head of the home repository's default branch.
struct Manifest {
    key: String,
    sha: String,
    cards: Vec<Map<String, Value>>,
}

fn manifest(server: &Server) -> Result<Manifest, ToolError> {
    let workspace = server
        .workspace
        .as_ref()
        .expect("home tools need a registry");
    let key = workspace
        .home()
        .expect("home tools need a home")
        .key
        .clone();
    let checkout = workspace
        .checkout(&key, None)
        .map_err(|refusal| refused(refusal, &key, None))?;
    let invalid = |reason: String| {
        let mut error = fail(
            "manifest_invalid",
            "The home repos.toml cannot be read as cards.",
        );
        error.details = json!({ "reason": reason });
        error
    };
    let bytes = workspace
        .blob(&key, &checkout.sha, MANIFEST)
        .ok_or_else(|| invalid(format!("{MANIFEST} is not on the default branch")))?;
    let text = String::from_utf8(bytes).map_err(|_| invalid("not UTF-8".into()))?;
    let document = toml_subset::parse(&text).map_err(invalid)?;
    let cards = document["repo"]
        .as_array()
        .filter(|cards| !cards.is_empty())
        .ok_or_else(|| invalid("it holds no [[repo]] table".into()))?
        .iter()
        .map(|card| match card {
            Value::Object(card) if card.get("key").is_some_and(Value::is_string) => {
                Ok(card.clone())
            }
            _ => Err(invalid("a [[repo]] table has no string key".into())),
        })
        .collect::<Result<_, _>>()?;
    Ok(Manifest {
        key,
        sha: checkout.sha,
        cards,
    })
}

fn key_of(card: &Map<String, Value>) -> &str {
    card["key"].as_str().unwrap_or_default()
}

fn strings(value: Option<&Value>) -> BTreeSet<String> {
    value
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}

pub(super) fn home_repos(server: &Server, _: &Map<String, Value>) -> Result<Value, ToolError> {
    let manifest = manifest(server)?;
    let repositories: Vec<Value> = manifest
        .cards
        .iter()
        .map(|card| {
            let mut entry = Map::from_iter([("key".to_owned(), card["key"].clone())]);
            for field in SUMMARY {
                entry.insert(
                    field.into(),
                    card.get(field).cloned().unwrap_or(Value::Null),
                );
            }
            Value::Object(entry)
        })
        .collect();
    Ok(json!({"home": manifest.key, "sha": manifest.sha, "repositories": repositories}))
}

pub(super) fn home_card(server: &Server, args: &Map<String, Value>) -> Result<Value, ToolError> {
    let manifest = manifest(server)?;
    let wanted = args["repository"].as_str().unwrap_or_default();
    let card = manifest
        .cards
        .into_iter()
        .find(|card| key_of(card) == wanted)
        .ok_or_else(|| {
            fail(
                "not_in_manifest",
                "The home repos.toml has no card with that key.",
            )
        })?;
    Ok(json!({"home": manifest.key, "sha": manifest.sha, "card": card}))
}

pub(super) fn home_drift(server: &Server, _: &Map<String, Value>) -> Result<Value, ToolError> {
    let workspace = server
        .workspace
        .as_ref()
        .expect("home tools need a registry");
    let manifest = manifest(server)?;
    let bundle = workspace.home().and_then(|home| home.bundle.clone());
    let org = server.org_of(&manifest.key);
    let registered: Vec<_> = workspace
        .repos()
        .iter()
        .filter(|repo| Some(&repo.org) == org.as_ref())
        .collect();
    let mut findings = Vec::new();
    let mut find = |repository: &str, check: &'static str, message: String| {
        findings.push(json!({"repository": repository, "check": check, "message": message}));
    };
    for card in &manifest.cards {
        let key = key_of(card);
        let archived = card.get("status").and_then(Value::as_str) == Some("archived");
        match registered.iter().find(|repo| repo.key == key) {
            None if !archived => find(
                key,
                "not_registered",
                "has a card but is not in the server registry".into(),
            ),
            None => {}
            Some(repo) => {
                let declared: BTreeSet<String> = repo.prefixes.iter().cloned().collect();
                let carded = strings(card.get("story_prefixes"));
                if declared != carded {
                    find(
                        key,
                        "prefix_mismatch",
                        format!("the registry declares {declared:?}, the card {carded:?}"),
                    );
                }
            }
        }
    }
    for repo in &registered {
        if !manifest.cards.iter().any(|card| key_of(card) == repo.key) {
            find(
                &repo.key,
                "not_in_manifest",
                format!("is in the server registry but has no card in {MANIFEST}"),
            );
        }
    }

    let mut repositories = Vec::new();
    let mut skipped = Vec::new();
    for card in &manifest.cards {
        let key = key_of(card);
        if !registered.iter().any(|repo| repo.key == key) {
            continue;
        }
        let checkout = match workspace.checkout(key, None) {
            Ok(checkout) => checkout,
            Err(refusal) => {
                let error = refused(refusal, key, None);
                find(
                    key,
                    "repository_unreadable",
                    format!("the server could not read it ({})", error.code),
                );
                skipped.push(json!({"repository": key, "reason": error.message}));
                continue;
            }
        };
        let read = |path: &str| workspace.blob(key, &checkout.sha, path);
        match [config::FILE, config::LEGACY_FILE]
            .iter()
            .find_map(|file| read(file))
        {
            None => find(
                key,
                "settings_missing",
                "has no story-time settings on its default branch".into(),
            ),
            Some(bytes) => {
                let prefix = serde_json::from_slice::<Value>(&bytes)
                    .ok()
                    .and_then(|settings| settings["prefix"].as_str().map(str::to_owned));
                let carded = strings(card.get("story_prefixes"));
                match prefix {
                    Some(prefix) if carded.contains(&prefix) => {}
                    prefix => find(
                        key,
                        "settings_prefix",
                        format!(
                            "story-time settings hold prefix {}, not one of the card's {carded:?}",
                            prefix.as_deref().unwrap_or("none")
                        ),
                    ),
                }
            }
        }
        let mut pin = Value::Null;
        let mut behind = Value::Null;
        if let Some(bundle) = bundle.as_deref().filter(|_| key != manifest.key) {
            let lock = format!("{bundle}/manifest.json");
            match read(&lock).map(|bytes| serde_json::from_slice::<Value>(&bytes)) {
                None => find(
                    key,
                    "bundle_missing",
                    format!("has no {lock} on its default branch"),
                ),
                Some(Err(_)) => find(key, "bundle_invalid", format!("{lock} is not JSON")),
                Some(Ok(lock_json)) => {
                    let files = lock_json["files"].as_object();
                    let commit = lock_json["home_commit"].as_str();
                    if files.is_none_or(Map::is_empty) || commit.is_none() {
                        find(
                            key,
                            "bundle_invalid",
                            format!("{lock} needs a non-empty files and a home_commit"),
                        );
                    }
                    for (name, recorded) in files.into_iter().flatten() {
                        let path = format!("{bundle}/{name}");
                        if !super::registry::plain_path(name) {
                            find(
                                key,
                                "bundle_invalid",
                                format!("{lock} lists the path {name:?}"),
                            );
                        } else if let Some(bytes) = read(&path) {
                            if Some(sha(&bytes).as_str()) != recorded.as_str() {
                                find(
                                    key,
                                    "bundle_modified",
                                    format!("{path} no longer matches its sha256 in {lock}"),
                                );
                            }
                        } else {
                            find(
                                key,
                                "bundle_file_missing",
                                format!("{path} is listed in {lock} but missing"),
                            );
                        }
                    }
                    if let Some(commit) = commit {
                        let full =
                            commit.len() == 40 && commit.bytes().all(|b| b.is_ascii_hexdigit());
                        pin = if full { json!(commit) } else { Value::Null };
                        match workspace.commits_between(&manifest.key, commit, &manifest.sha) {
                            Some(0) => behind = json!(0),
                            Some(count) => {
                                behind = json!(count);
                                find(
                                    key,
                                    "pin_behind",
                                    format!(
                                        "its bundle is {count} home commit{} behind {}",
                                        if count == 1 { "" } else { "s" },
                                        manifest.key
                                    ),
                                );
                            }
                            None => find(
                                key,
                                "bundle_invalid",
                                format!("its home_commit is not a commit of {}", manifest.key),
                            ),
                        }
                    }
                }
            }
        }
        repositories
            .push(json!({"key": key, "sha": checkout.sha, "home_commit": pin, "behind": behind}));
    }
    Ok(json!({
        "home": manifest.key,
        "sha": manifest.sha,
        "findings": findings,
        "repositories": repositories,
        "skipped": skipped,
    }))
}

fn head() -> Value {
    json!({"home": {"type": "string"}, "sha": {"type": "string"}})
}

fn repos_schema() -> Value {
    let nullable = |kind: Value| json!({"anyOf": [kind, {"type": "null"}]});
    let mut fields = Map::from_iter([("key".to_owned(), json!({"type": "string"}))]);
    for field in SUMMARY {
        fields.insert(field.into(), nullable(json!({})));
    }
    fields["purpose"] = nullable(json!({"type": "string"}));
    fields["status"] = nullable(json!({"type": "string"}));
    for list in ["owns", "does_not_own", "story_prefixes"] {
        fields[list] = nullable(texts());
    }
    let mut required = vec!["key"];
    required.extend(SUMMARY);
    let mut properties = head();
    properties["repositories"] =
        json!({"type": "array", "items": object(&required, Value::Object(fields))});
    with_redactions(object(&["home", "sha", "repositories"], properties))
}

fn card_schema() -> Value {
    let mut properties = head();
    properties["card"] =
        json!({"type": "object", "required": ["key"], "properties": {"key": {"type": "string"}}});
    with_redactions(object(&["home", "sha", "card"], properties))
}

fn drift_schema() -> Value {
    let text = json!({"type": "string"});
    let nullable_text = json!({"type": ["string", "null"]});
    let finding = object(
        &["repository", "check", "message"],
        json!({"repository": text, "check": {"enum": CHECKS}, "message": text}),
    );
    let repository = object(
        &["key", "sha", "home_commit", "behind"],
        json!({"key": text, "sha": text, "home_commit": nullable_text, "behind": {"type": ["integer", "null"], "minimum": 0}}),
    );
    let skipped = object(
        &["repository", "reason"],
        json!({"repository": text, "reason": text}),
    );
    let mut properties = head();
    properties["findings"] = json!({"type": "array", "items": finding});
    properties["repositories"] = json!({"type": "array", "items": repository});
    properties["skipped"] = json!({"type": "array", "items": skipped});
    with_redactions(object(
        &["home", "sha", "findings", "repositories", "skipped"],
        properties,
    ))
}

/// Whether `name` is a home tool. Every home tool reads the home org, so a caller needs it.
pub(super) fn handles(name: &str) -> bool {
    TOOLS.iter().any(|tool| tool.name == name)
}

pub(super) const TOOLS: [Tool; 3] = [
    Tool {
        name: "home_repos",
        hints: READ,
        description: "Each repository card in the org's home repos.toml, at the head of the home repository's default branch: key, purpose, owns, does_not_own, story_prefixes and status.",
        fields: &[],
        required: &[],
        output: repos_schema,
        run: home_repos,
    },
    Tool {
        name: "home_card",
        hints: READ,
        description: "The full card of one repository in the org's home repos.toml, every field as written.",
        fields: &[REPOSITORY],
        required: &["repository"],
        output: card_schema,
        run: home_card,
    },
    Tool {
        name: "home_drift",
        hints: READ,
        description: "What differs from the home repos.toml: cards missing from the server registry and registered repositories with no card, prefixes that disagree, story-time settings whose prefix is not on the card, and, when the registry names a home bundle, vendored files whose sha256 no longer matches the bundle's manifest.json and how many home commits each bundle's home_commit lags. Each repository is read at the head of its default branch, and one the server cannot read is a repository_unreadable finding.",
        fields: &[],
        required: &[],
        output: drift_schema,
        run: home_drift,
    },
];
