//! ST-237: the toil tools. `story_toil_list` and `story_toil_show` read the ledger;
//! under `--write`, `story_toil_record` and `story_toil_set` change it through the same use
//! cases as `story toil record` and `story toil set`, under the repository lock. A registry
//! server proposes story changes as pull requests and has no ledger path for that yet, so it
//! refuses the toil writes.

use super::{fail, field_error, Field, Hints, Kind, Server, Tool, ToolError, READ, REPOSITORY};
use crate::toil::{
    ledger::Occurrence,
    project,
    service::{self, PatchInput},
    view,
};
use chrono::Utc;
use serde_json::{json, Map, Value};

const TASK: Field = Field {
    name: "task",
    kind: Kind::NonEmpty(64),
};
const WRITE: Hints = Hints {
    read_only: false,
    destructive: false,
    idempotent: true,
    open_world: false,
};
const DRY_RUN: Field = Field {
    name: "dry_run",
    kind: Kind::Flag(false),
};

pub(super) const TOOLS: [Tool; 4] = [
    Tool {
        name: "story_toil_list",
        hints: READ,
        description: "The toil ledger: routine tasks done by hand, sorted by count, with how many rows are still prose (layer how or must-prose) and the toil lint findings (toil.spike at the threshold, toil.closed-with-playbook, toil.orphan-playbook, toil.must-is-prose, toil.table-drift).",
        fields: &[REPOSITORY],
        required: &[],
        output: list_schema,
        run: toil_list,
    },
    Tool {
        name: "story_toil_show",
        hints: READ,
        description: "One toil row: its occurrences, layer, status, links to its spike, removing story, check and playbook, and any recorded no.",
        fields: &[REPOSITORY, TASK],
        required: &["task"],
        output: task_schema,
        run: toil_show,
    },
    Tool {
        name: "story_toil_record",
        hints: WRITE,
        description: "Record one routine task done by hand, as story toil record does: adds the row or an occurrence. Idempotent per task, day and context: one task done for several items in one sitting counts once. At the threshold the result has needsSpike true; then file the spike with story_create or `story new --type spike --toil <task>`. Writes the local ledger and its rendered table only.",
        fields: &[
            REPOSITORY,
            TASK,
            Field { name: "evidence", kind: Kind::NonEmpty(2000) },
            Field { name: "description", kind: Kind::Text(300) },
            Field { name: "context", kind: Kind::Text(200) },
            Field { name: "date", kind: Kind::Text(10) },
            DRY_RUN,
        ],
        required: &["task", "evidence"],
        output: record_schema,
        run: toil_record,
    },
    Tool {
        name: "story_toil_set",
        hints: WRITE,
        description: "Change one toil row, as story toil set does: its layer (how, must-prose, must-check, prove, what), status (open or closed: closed only once its playbook is deleted), and links to its spike, removing story, check and playbook (an empty string clears a link). no records a no with its reason (ending, judgment or cost, with reason in words), which stops toil.spike; no none clears it. A repeated set changes nothing.",
        fields: &[
            REPOSITORY,
            TASK,
            Field { name: "description", kind: Kind::Text(300) },
            Field { name: "layer", kind: Kind::Choice(&["how", "must-prose", "must-check", "prove", "what"]) },
            Field { name: "status", kind: Kind::Choice(&["open", "closed"]) },
            Field { name: "spike", kind: Kind::Text(64) },
            Field { name: "story", kind: Kind::Text(64) },
            Field { name: "check", kind: Kind::Text(300) },
            Field { name: "playbook", kind: Kind::Text(300) },
            Field { name: "no", kind: Kind::Choice(&["ending", "judgment", "cost", "none"]) },
            Field { name: "reason", kind: Kind::Text(500) },
            DRY_RUN,
        ],
        required: &["task"],
        output: set_schema,
        run: toil_set,
    },
];

fn text<'a>(args: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    args.get(key).and_then(Value::as_str)
}

fn today() -> String {
    Utc::now().format("%Y-%m-%d").to_string()
}

fn refused(message: String) -> ToolError {
    fail("invalid_value", &message)
}

fn hosted_refusal(server: &Server) -> Result<(), ToolError> {
    if server.workspace.is_some() {
        return Err(fail(
            "not_supported",
            "This server proposes changes as pull requests and cannot write the toil ledger yet. Record toil with story toil in the repository.",
        ));
    }
    Ok(())
}

fn toil_list(server: &Server, args: &Map<String, Value>) -> Result<Value, ToolError> {
    let repo = server.open(args)?;
    let ledger_repo = project::repository(&repo.root.path, &repo.settings);
    let ledger = project::ledger(&ledger_repo).map_err(|m| fail("toil_malformed", &m))?;
    let (stories, _) = repo.stories()?;
    let findings = project::lint_findings(&repo.root.path, &repo.settings, &stories)
        .map_err(|m| fail("toil_malformed", &m))?
        .unwrap_or_default();
    let mut out = view::list(&ledger, &ledger_repo.settings, &findings);
    out["repository"] = json!(repo.root.key);
    Ok(repo.at(out))
}

fn toil_show(server: &Server, args: &Map<String, Value>) -> Result<Value, ToolError> {
    let repo = server.open(args)?;
    let ledger_repo = project::repository(&repo.root.path, &repo.settings);
    let ledger = project::ledger(&ledger_repo).map_err(|m| fail("toil_malformed", &m))?;
    let id = text(args, "task").unwrap_or_default();
    let task = ledger.get(id).ok_or_else(|| {
        let mut error = fail(
            "toil_not_found",
            &format!("No toil row {id} in {}.", ledger_repo.settings.ledger),
        );
        error.details = json!({ "task": id });
        error
    })?;
    Ok(repo.at(json!({
        "repository": repo.root.key,
        "task": view::task(task, &ledger_repo.settings),
    })))
}

fn toil_record(server: &Server, args: &Map<String, Value>) -> Result<Value, ToolError> {
    hosted_refusal(server)?;
    let (repo, _lock) = server.lock(args)?;
    let ledger_repo = project::repository(&repo.root.path, &repo.settings);
    let occurrence = Occurrence {
        date: text(args, "date")
            .filter(|d| !d.is_empty())
            .map_or_else(today, str::to_owned),
        context: text(args, "context")
            .filter(|c| !c.trim().is_empty())
            .map_or_else(
                || project::default_context(&repo.root.path, &repo.settings),
                str::to_owned,
            ),
        evidence: text(args, "evidence").unwrap_or_default().to_owned(),
    };
    let dry_run = args
        .get("dry_run")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let id = text(args, "task").unwrap_or_default();
    let outcome = service::record(
        &ledger_repo,
        id,
        text(args, "description"),
        occurrence,
        dry_run,
    )
    .map_err(refused)?;
    Ok(json!({
        "repository": repo.root.key,
        "recorded": view::recorded(&outcome.recorded),
        "dryRun": dry_run,
        "threshold": ledger_repo.settings.threshold,
        "needsSpike": view::needs_spike(&outcome.task, &ledger_repo.settings),
        "task": view::task(&outcome.task, &ledger_repo.settings),
    }))
}

fn toil_set(server: &Server, args: &Map<String, Value>) -> Result<Value, ToolError> {
    hosted_refusal(server)?;
    let (repo, _lock) = server.lock(args)?;
    let ledger_repo = project::repository(&repo.root.path, &repo.settings);
    let date = today();
    let patch = service::patch(&PatchInput {
        description: text(args, "description"),
        layer: text(args, "layer"),
        status: text(args, "status"),
        spike: text(args, "spike"),
        story: text(args, "story"),
        check: text(args, "check"),
        playbook: text(args, "playbook"),
        no: text(args, "no"),
        reason: text(args, "reason"),
        date: &date,
    })
    .map_err(|m| field_error("invalid_value", "task", m))?;
    let dry_run = args
        .get("dry_run")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let id = text(args, "task").unwrap_or_default();
    let (changed, task) = service::set(&ledger_repo, id, &patch, dry_run).map_err(refused)?;
    Ok(json!({
        "repository": repo.root.key,
        "changed": changed,
        "dryRun": dry_run,
        "task": view::task(&task, &ledger_repo.settings),
    }))
}

fn object(required: &[&str], properties: Value) -> Value {
    super::with_redactions(
        json!({"type": "object", "required": required, "properties": properties}),
    )
}

fn task_value() -> Value {
    let nullable = json!({"type": ["string", "null"]});
    json!({
        "type": "object",
        "required": ["id", "description", "count", "layer", "status", "needsSpike", "occurrences"],
        "properties": {
            "id": {"type": "string"},
            "description": {"type": "string"},
            "count": {"type": "integer", "minimum": 0},
            "layer": {"enum": ["how", "must-prose", "must-check", "prove", "what"]},
            "status": {"enum": ["open", "closed"]},
            "spike": nullable,
            "story": nullable,
            "check": nullable,
            "playbook": nullable,
            "decision": {"type": ["object", "null"]},
            "needsSpike": {"type": "boolean"},
            "occurrences": {"type": "array", "items": {"type": "object"}},
        }
    })
}

fn list_schema() -> Value {
    object(
        &["repository", "threshold", "summary", "tasks", "findings"],
        json!({
            "repository": {"type": "string"},
            "threshold": {"type": "integer", "minimum": 1},
            "ledger": {"type": "string"},
            "summary": {"type": "object"},
            "tasks": {"type": "array", "items": task_value()},
            "findings": {"type": "array", "items": {"type": "object"}},
        }),
    )
}

fn task_schema() -> Value {
    object(
        &["repository", "task"],
        json!({"repository": {"type": "string"}, "task": task_value()}),
    )
}

fn record_schema() -> Value {
    object(
        &[
            "repository",
            "recorded",
            "dryRun",
            "threshold",
            "needsSpike",
            "task",
        ],
        json!({
            "repository": {"type": "string"},
            "recorded": {"enum": ["new-row", "new-occurrence", "already-recorded"]},
            "dryRun": {"type": "boolean"},
            "threshold": {"type": "integer", "minimum": 1},
            "needsSpike": {"type": "boolean"},
            "task": task_value(),
        }),
    )
}

fn set_schema() -> Value {
    object(
        &["repository", "changed", "dryRun", "task"],
        json!({
            "repository": {"type": "string"},
            "changed": {"type": "boolean"},
            "dryRun": {"type": "boolean"},
            "task": task_value(),
        }),
    )
}
