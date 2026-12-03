//! `story toil record|list|show|set|render`.

use super::{
    ledger::{Decision, Layer, NoReason, Occurrence, Patch, Recorded, Status},
    project, render,
    repository::LedgerRepository,
    view,
};
use crate::{
    adoption_apply,
    config::{self, Flags},
    list, Failure,
};
use chrono::Utc;
use serde_json::{json, Value};

const USAGE: &str = "Usage: story toil <command>\n\n\
  record <task-id> --evidence <link> [--description TEXT] [--context CTX] [--date YYYY-MM-DD] [--dry-run] [--json]\n\
      Adds a row or an occurrence. One task done several times in one sitting counts once:\n\
      a second record on the same date and context changes nothing.\n\
  list [--json]                 Rows sorted by count, with how much of the ledger is still prose.\n\
  show <task-id> [--json]       One row with its occurrences and links.\n\
  set <task-id> [--description TEXT] [--layer how|must-prose|must-check|prove|what]\n\
      [--status open|closed] [--spike ID] [--story ID] [--check PATH] [--playbook PATH]\n\
      [--no ending|judgment|cost --reason TEXT] [--no none] [--dry-run] [--json]\n\
      Links a row to its spike, removing story, check or playbook, or records a no.\n\
      An empty value clears a link; --no none clears a no whose reason stopped holding.\n\
  render                        Regenerates the markdown table from the ledger.\n\n\
At the threshold (toil.threshold, default 3) story lint reports toil.spike until the row links\n\
a spike (story new --type spike --toil <task-id>) or records a no.";

pub fn run(args: &[String]) -> Result<String, Failure> {
    let (command, rest) = match args.split_first() {
        Some((command, rest)) if !matches!(command.as_str(), "--help" | "-h" | "help") => {
            (command.as_str(), rest)
        }
        Some(_) => return Ok(format!("{USAGE}\n")),
        None => return Err(usage("")),
    };
    let flags = Flags::parse(rest)?;
    let loaded = config::load(flags.value("config"))?;
    let settings =
        config::parse(&loaded.raw).map_err(|e| format!("{}: {e}", loaded.path.display()))?;
    let root = loaded.root.clone();
    let repo = project::repository(&root, &settings);
    match command {
        "record" => record(&flags, &root, &settings, &repo),
        "list" => list(&flags, &root, &settings, &repo),
        "show" => show(&flags, &repo),
        "set" => set(&flags, &root, &repo),
        "render" => {
            let _lock = adoption_apply::lock_for_write(&root)?;
            let ledger = project::ledger(&repo)?;
            repo.save(&ledger)?;
            Ok(format!("{} rendered from {}.\n", repo.settings.table, repo.settings.ledger))
        }
        other => Err(usage(&format!("Unknown toil command \"{other}\"."))),
    }
}

fn usage(message: &str) -> Failure {
    let message = if message.is_empty() {
        USAGE.to_owned()
    } else {
        format!("{message}\n\n{USAGE}")
    };
    Failure { code: 2, message }
}

fn task_id(flags: &Flags) -> Result<&str, Failure> {
    match flags.positional.as_slice() {
        [id] => Ok(id),
        _ => Err(usage("Name one toil task id.")),
    }
}

fn today() -> String {
    Utc::now().format("%Y-%m-%d").to_string()
}

fn pretty(value: &Value) -> String {
    format!("{}\n", serde_json::to_string_pretty(value).expect("json"))
}

fn record(
    flags: &Flags,
    root: &std::path::Path,
    settings: &Value,
    repo: &super::repository::FileLedgerRepository,
) -> Result<String, Failure> {
    let id = task_id(flags)?;
    let evidence = flags
        .value("evidence")
        .ok_or_else(|| usage("story toil record needs --evidence <link>: the work done by hand."))?;
    let occurrence = Occurrence {
        date: flags.value("date").map_or_else(today, str::to_owned),
        context: flags
            .value("context")
            .map_or_else(|| project::default_context(root, settings), str::to_owned),
        evidence: evidence.to_owned(),
    };
    let dry_run = flags.has("dry-run");
    let _lock = if dry_run { None } else { adoption_apply::lock_for_write(root)? };
    let mut ledger = project::ledger(repo)?;
    let outcome = ledger.record(id, flags.value("description"), occurrence.clone())?;
    if !dry_run && outcome != Recorded::AlreadyRecorded {
        repo.save(&ledger)?;
    }
    let task = ledger.get(id).expect("recorded row");
    let needs_spike = view::needs_spike(task, &repo.settings);
    if flags.has("json") {
        return Ok(pretty(&json!({
            "recorded": view::recorded(&outcome),
            "dryRun": dry_run,
            "threshold": repo.settings.threshold,
            "needsSpike": needs_spike,
            "task": view::task(task, &repo.settings),
        })));
    }
    let prefix = if dry_run { "Dry run: would record" } else { "Recorded" };
    let mut out = match outcome {
        Recorded::AlreadyRecorded => format!(
            "{id} was already recorded on {} in {}; nothing changed ({} of {}).\n",
            occurrence.date,
            occurrence.context,
            task.count(),
            repo.settings.threshold
        ),
        _ => format!(
            "{prefix} {id} on {} in {} ({} of {}).\n",
            occurrence.date,
            occurrence.context,
            task.count(),
            repo.settings.threshold
        ),
    };
    if needs_spike {
        out.push_str(&format!(
            "{id} is a habit: done by hand {} times. Spike it: story new --type spike --toil {id}\n",
            task.count()
        ));
    }
    Ok(out)
}

fn list(
    flags: &Flags,
    root: &std::path::Path,
    settings: &Value,
    repo: &super::repository::FileLedgerRepository,
) -> Result<String, Failure> {
    let ledger = project::ledger(repo)?;
    let dir = list::backlog_dir(flags.value("dir"), root, settings)?;
    let stories = list::stories(&dir, None).unwrap_or_default();
    let findings = project::lint_findings(root, settings, &stories)?.unwrap_or_default();
    if flags.has("json") {
        return Ok(pretty(&view::list(&ledger, &repo.settings, &findings)));
    }
    if ledger.tasks.is_empty() {
        return Ok(format!(
            "No toil recorded in {}. Record a routine task done by hand: story toil record <task-id> --evidence <link>\n",
            repo.settings.ledger
        ));
    }
    let mut out = format!("{}\n\n", render::prose_summary(&ledger));
    for task in render::by_count(&ledger) {
        let flag = if view::needs_spike(task, &repo.settings) { "  needs a spike" } else { "" };
        out.push_str(&format!(
            "{:>3}  {:<11} {:<7} {:<24} {}{flag}\n",
            task.count(),
            task.layer.name(),
            task.status.name(),
            task.id,
            task.description
        ));
    }
    Ok(out)
}

fn show(flags: &Flags, repo: &super::repository::FileLedgerRepository) -> Result<String, Failure> {
    let id = task_id(flags)?;
    let ledger = project::ledger(repo)?;
    let task = ledger
        .get(id)
        .ok_or_else(|| format!("No toil row {id} in {}.", repo.settings.ledger))?;
    if flags.has("json") {
        return Ok(pretty(&json!({ "task": view::task(task, &repo.settings) })));
    }
    let mut out = format!(
        "{}  {}\n  count {} (threshold {}), layer {}, {}\n",
        task.id,
        task.description,
        task.count(),
        repo.settings.threshold,
        task.layer.name(),
        task.status.name()
    );
    for (name, value) in [
        ("spike", &task.spike),
        ("story", &task.story),
        ("check", &task.check),
        ("playbook", &task.playbook),
    ] {
        if let Some(value) = value {
            out.push_str(&format!("  {name}: {value}\n"));
        }
    }
    if let Some(d) = &task.decision {
        out.push_str(&format!("  no ({}, {}): {}\n", d.reason.name(), d.date, d.detail));
    }
    if view::needs_spike(task, &repo.settings) {
        out.push_str(&format!("  needs a spike: story new --type spike --toil {id}\n"));
    }
    for o in &task.occurrences {
        out.push_str(&format!("  - {} {} {}\n", o.date, o.context, o.evidence));
    }
    Ok(out)
}

fn set(
    flags: &Flags,
    root: &std::path::Path,
    repo: &super::repository::FileLedgerRepository,
) -> Result<String, Failure> {
    let id = task_id(flags)?;
    let link = |key: &str| flags.value(key).map(|v| Some(v.to_owned()).filter(|v| !v.is_empty()));
    let decision = match (flags.value("no"), flags.value("reason")) {
        (None, None) => None,
        (None, Some(_)) => return Err(usage("--reason goes with --no ending|judgment|cost.")),
        (Some("none"), _) => Some(None),
        (Some(reason), detail) => Some(Some(Decision {
            reason: NoReason::parse(reason)?,
            detail: detail
                .ok_or_else(|| usage("A recorded no needs --reason TEXT."))?
                .to_owned(),
            date: flags.value("date").map_or_else(today, str::to_owned),
        })),
    };
    let patch = Patch {
        description: flags.value("description").map(str::to_owned),
        layer: flags.value("layer").map(Layer::parse).transpose()?,
        status: flags.value("status").map(Status::parse).transpose()?,
        spike: link("spike"),
        story: link("story"),
        check: link("check"),
        playbook: link("playbook"),
        decision,
    };
    if patch == Patch::default() {
        return Err(usage("story toil set needs at least one change."));
    }
    let dry_run = flags.has("dry-run");
    let _lock = if dry_run { None } else { adoption_apply::lock_for_write(root)? };
    let mut ledger = project::ledger(repo)?;
    let changed = ledger.apply(id, &patch)?;
    if changed && !dry_run {
        repo.save(&ledger)?;
    }
    let task = ledger.get(id).expect("patched row");
    if flags.has("json") {
        return Ok(pretty(&json!({
            "changed": changed,
            "dryRun": dry_run,
            "task": view::task(task, &repo.settings),
        })));
    }
    Ok(match (changed, dry_run) {
        (false, _) => format!("{id} already says that; nothing changed.\n"),
        (true, true) => format!("Dry run: would update {id}.\n"),
        (true, false) => format!("{id} updated.\n"),
    })
}
