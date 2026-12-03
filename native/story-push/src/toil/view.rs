//! The JSON shapes `story toil --json` and the MCP toil tools share.

use super::{
    ledger::{Ledger, Recorded, Task},
    render,
    rules::ToilFinding,
    settings::ToilSettings,
};
use serde_json::{json, Map, Value};

pub(crate) fn task(task: &Task, settings: &ToilSettings) -> Value {
    json!({
        "id": task.id,
        "description": task.description,
        "count": task.count(),
        "layer": task.layer.name(),
        "status": task.status.name(),
        "spike": task.spike,
        "story": task.story,
        "check": task.check,
        "playbook": task.playbook,
        "decision": task.decision.as_ref().map(|d| json!({
            "reason": d.reason.name(),
            "detail": d.detail,
            "date": d.date,
        })),
        "needsSpike": needs_spike(task, settings),
        "occurrences": task.occurrences.iter().map(|o| json!({
            "date": o.date,
            "context": o.context,
            "evidence": o.evidence,
        })).collect::<Vec<_>>(),
    })
}

/// The `toil.spike` condition, for a caller that shows one row.
pub(crate) fn needs_spike(task: &Task, settings: &ToilSettings) -> bool {
    task.status == super::ledger::Status::Open
        && task.count() as u64 >= settings.threshold
        && task.spike.is_none()
        && task.decision.is_none()
}

pub(crate) fn recorded(outcome: &Recorded) -> &'static str {
    match outcome {
        Recorded::NewRow => "new-row",
        Recorded::NewOccurrence => "new-occurrence",
        Recorded::SameSitting => "already-recorded",
    }
}

pub(crate) fn summary(ledger: &Ledger) -> Value {
    let breakdown = render::breakdown(ledger);
    let layers: Map<String, Value> = breakdown
        .iter()
        .map(|(layer, n)| (layer.name().to_owned(), json!(n)))
        .collect();
    let prose: usize = breakdown
        .iter()
        .filter(|(l, _)| l.is_prose())
        .map(|(_, n)| n)
        .sum();
    json!({ "rows": ledger.tasks.len(), "prose": prose, "layers": layers })
}

pub(crate) fn list(ledger: &Ledger, settings: &ToilSettings, findings: &[ToilFinding]) -> Value {
    json!({
        "threshold": settings.threshold,
        "ledger": settings.ledger,
        "summary": summary(ledger),
        "tasks": render::by_count(ledger).into_iter().map(|t| task(t, settings)).collect::<Vec<_>>(),
        "findings": findings.iter().map(finding).collect::<Vec<_>>(),
    })
}

pub(crate) fn finding(f: &ToilFinding) -> Value {
    json!({
        "rule": f.rule,
        "invest": "toil",
        "severity": f.severity.name(),
        "message": f.message,
        "task": f.task,
    })
}
