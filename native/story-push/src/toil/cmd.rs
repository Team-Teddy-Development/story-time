//! `story toil record|list|show|set|render`.

use super::{
    ledger::{require_layer, require_task_id, Ledger, Occurrence, Recorded, Row},
    load, render as render_table, save, Disk, Files, Settings,
};
use crate::{
    adoption_apply,
    config::{self, Flags},
    list, Failure,
};
use chrono::{NaiveDate, Utc};
use serde_json::json;
use std::path::PathBuf;

pub const USAGE: &str = "Usage: story toil record <task-id> --evidence <link> [--context C] [--description D] [--date YYYY-MM-DD] [--dry-run] [--json]\n\
       story toil list [--json]\n\
       story toil show <task-id> [--json]\n\
       story toil set <task-id> [--description D] [--layer how|must-prose|must-check|prove|what] [--spike ID] [--removed-by ID] [--no REASON] [--check-path P] [--playbook P] [--closed true|false] [--dry-run] [--json]\n\
       story toil render [--check]";

struct Context {
    settings: Settings,
    root: PathBuf,
}

fn context(flags: &Flags) -> Result<Context, String> {
    let loaded = config::load(flags.value("config"))?;
    let raw = config::parse(&loaded.raw).map_err(|e| format!("{}: {e}", loaded.path.display()))?;
    let dir = list::backlog_dir(flags.value("dir"), &loaded.root, &raw)?;
    Ok(Context {
        settings: Settings::from(&raw, &loaded.root, &dir),
        root: loaded.root,
    })
}

fn usage(message: &str) -> Failure {
    Failure {
        code: 2,
        message: format!("{message}\n{USAGE}"),
    }
}

pub fn run(args: &[String]) -> Result<(String, u8), Failure> {
    let Some((sub, rest)) = args.split_first() else {
        return Err(usage("story toil needs a subcommand."));
    };
    let flags = Flags::parse(rest)?;
    let ctx = context(&flags)?;
    let mut files = Disk;
    match sub.as_str() {
        "record" => record(&flags, &ctx, &mut files),
        "list" => list(&flags, &ctx, &files),
        "show" => show(&flags, &ctx, &files),
        "set" => set(&flags, &ctx, &mut files),
        "render" => render(&flags, &ctx, &mut files),
        "--help" | "-h" | "help" => Ok((format!("{USAGE}\n"), 0)),
        other => Err(usage(&format!("Unknown toil subcommand \"{other}\"."))),
    }
}

fn task(flags: &Flags) -> Result<&str, Failure> {
    match flags.positional.as_slice() {
        [id] => {
            require_task_id(id)?;
            Ok(id)
        }
        _ => Err(usage("Name exactly one task id.")),
    }
}

fn row<'a>(ledger: &'a Ledger, id: &str, ctx: &Context) -> Result<&'a Row, Failure> {
    ledger.get(id).ok_or_else(|| {
        Failure::from(format!(
            "No toil row \"{id}\" in {}.",
            ctx.settings.ledger.display()
        ))
    })
}

/// Writes under the repository lock, unless `--dry-run`.
fn commit(
    flags: &Flags,
    ctx: &Context,
    files: &mut dyn Files,
    ledger: &Ledger,
) -> Result<(), Failure> {
    if flags.has("dry-run") {
        return Ok(());
    }
    let _lock = adoption_apply::lock_for_write(&ctx.root)?;
    save(files, &ctx.settings, ledger)?;
    Ok(())
}

fn record(flags: &Flags, ctx: &Context, files: &mut dyn Files) -> Result<(String, u8), Failure> {
    let id = task(flags)?;
    let evidence = flags
        .value("evidence")
        .map(str::trim)
        .filter(|e| !e.is_empty())
        .ok_or_else(|| usage("story toil record needs --evidence <link>."))?;
    let date = match flags.value("date") {
        Some(date) => {
            NaiveDate::parse_from_str(date, "%Y-%m-%d")
                .map_err(|_| usage(&format!("--date must be YYYY-MM-DD; got \"{date}\".")))?;
            date.to_owned()
        }
        None => Utc::now().format("%Y-%m-%d").to_string(),
    };
    let context = flags
        .value("context")
        .map(str::trim)
        .filter(|c| !c.is_empty())
        .map_or_else(
            || {
                ctx.root
                    .file_name()
                    .map_or_else(|| "local".into(), |n| n.to_string_lossy().into_owned())
            },
            str::to_owned,
        );
    let mut ledger = load(files, &ctx.settings)?;
    let action = ledger.record(
        id,
        flags.value("description"),
        Occurrence {
            date,
            context,
            evidence: evidence.to_owned(),
        },
    )?;
    if action != Recorded::Unchanged {
        commit(flags, ctx, files, &ledger)?;
    }
    let row = ledger.get(id).expect("recorded");
    let threshold = ctx.settings.threshold;
    let needs = row.needs_spike(threshold);
    if flags.has("json") {
        let out = json!({
            "id": id,
            "action": action.name(),
            "count": row.count(),
            "threshold": threshold,
            "spike_required": needs,
            "dry_run": flags.has("dry-run"),
            "row": row.json(),
        });
        return Ok((format!("{out}\n"), 0));
    }
    let mut out = match action {
        Recorded::Unchanged => format!(
            "{id}: already counted for this day and context ({} of {threshold}).",
            row.count()
        ),
        _ => format!("{id}: {} ({} of {threshold}).", action.name(), row.count()),
    };
    if needs {
        out.push_str(&format!(
            "\nThis is a habit. File a time-boxed spike: story new --type spike --toil {id} --title \"...\", or record a no: story toil set {id} --no \"<reason>\"."
        ));
    }
    if flags.has("dry-run") {
        out.push_str("\nDry run: nothing written.");
    }
    Ok((format!("{out}\n"), 0))
}

fn list(flags: &Flags, ctx: &Context, files: &dyn Files) -> Result<(String, u8), Failure> {
    let ledger = load(files, &ctx.settings)?;
    let rows = ledger.by_count();
    if flags.has("json") {
        let layers: serde_json::Map<_, _> = ledger
            .layers()
            .into_iter()
            .map(|(l, n)| (l.to_owned(), json!(n)))
            .collect();
        let out = json!({
            "threshold": ctx.settings.threshold,
            "rows": rows.iter().map(|r| r.json()).collect::<Vec<_>>(),
            "layers": layers,
            "prose": ledger.prose(),
            "total": ledger.rows.len(),
        });
        return Ok((format!("{out}\n"), 0));
    }
    if rows.is_empty() {
        return Ok(("No toil recorded.\n".into(), 0));
    }
    let width = rows.iter().map(|r| r.id.len()).max().unwrap_or(4).max(4);
    let mut out = format!(
        "{:<width$}  COUNT  {:<10}  {:<8}  SPIKE\n",
        "TASK", "LAYER", "STATUS"
    );
    for r in &rows {
        let flag = if r.needs_spike(ctx.settings.threshold) {
            "  needs spike"
        } else {
            ""
        };
        out.push_str(&format!(
            "{:<width$}  {:>5}  {:<10}  {:<8}  {}{flag}\n",
            r.id,
            r.count(),
            r.layer,
            r.status(),
            r.spike.as_deref().unwrap_or("-")
        ));
    }
    let layers = ledger
        .layers()
        .iter()
        .map(|(l, n)| format!("{l} {n}"))
        .collect::<Vec<_>>()
        .join(", ");
    out.push_str(&format!(
        "\nLayers: {layers}. {} of {} rows still prose.\n",
        ledger.prose(),
        ledger.rows.len()
    ));
    Ok((out, 0))
}

fn show(flags: &Flags, ctx: &Context, files: &dyn Files) -> Result<(String, u8), Failure> {
    let id = task(flags)?;
    let ledger = load(files, &ctx.settings)?;
    let r = row(&ledger, id, ctx)?;
    if flags.has("json") {
        return Ok((format!("{}\n", r.json()), 0));
    }
    let mut out = format!(
        "{}  {}\nlayer: {}  status: {}  count: {} of {}\n",
        r.id,
        r.description,
        r.layer,
        r.status(),
        r.count(),
        ctx.settings.threshold
    );
    for (key, value) in [
        ("spike", &r.spike),
        ("removed by", &r.removed_by),
        ("no", &r.no),
        ("check", &r.check),
        ("playbook", &r.playbook),
    ] {
        if let Some(value) = value {
            out.push_str(&format!("{key}: {value}\n"));
        }
    }
    for o in &r.occurrences {
        out.push_str(&format!("- {} {} {}\n", o.date, o.context, o.evidence));
    }
    Ok((out, 0))
}

/// An empty value clears an optional link.
fn link(value: &str) -> Option<String> {
    let value = value.trim();
    (!value.is_empty()).then(|| value.to_owned())
}

fn set(flags: &Flags, ctx: &Context, files: &mut dyn Files) -> Result<(String, u8), Failure> {
    let id = task(flags)?;
    let mut ledger = load(files, &ctx.settings)?;
    row(&ledger, id, ctx)?;
    let r = ledger.get_mut(id).expect("checked");
    let mut changed = Vec::new();
    for name in flags.names() {
        let value = flags.value(name).unwrap_or_default();
        match name.as_str() {
            "description" => {
                r.description = link(value).ok_or("--description cannot be empty.")?;
            }
            "layer" => {
                require_layer(value)?;
                r.layer = value.to_owned();
            }
            "spike" => r.spike = link(value),
            "removed-by" => r.removed_by = link(value),
            "no" => {
                r.no = Some(link(value).ok_or(
                    "A recorded no needs its reason, such as \"the task ends with the migration\".",
                )?);
            }
            "check-path" => r.check = link(value),
            "playbook" => r.playbook = link(value),
            "closed" => {
                r.closed = match value {
                    "true" => true,
                    "false" => false,
                    _ => return Err(usage("--closed takes true or false.")),
                };
            }
            "json" | "dry-run" | "config" | "dir" => continue,
            other => return Err(usage(&format!("Unknown flag --{other}."))),
        }
        changed.push(name.clone());
    }
    if changed.is_empty() {
        return Err(usage("Name at least one field to set."));
    }
    let json_row = r.json();
    commit(flags, ctx, files, &ledger)?;
    Ok(if flags.has("json") {
        (format!("{json_row}\n"), 0)
    } else {
        (format!("{id}: set {}\n", changed.join(", ")), 0)
    })
}

fn render(flags: &Flags, ctx: &Context, files: &mut dyn Files) -> Result<(String, u8), Failure> {
    let ledger = load(files, &ctx.settings)?;
    let expected = render_table(&ledger, &ctx.settings);
    let table = &ctx.settings.table;
    if flags.has("check") {
        return match files.read(table)? {
            Some(actual) if actual == expected => {
                Ok((format!("{} matches the ledger.\n", table.display()), 0))
            }
            _ => Err(Failure {
                code: 1,
                message: format!(
                    "{} is missing or was hand-edited. Regenerate it with story toil render.",
                    table.display()
                ),
            }),
        };
    }
    let _lock = adoption_apply::lock_for_write(&ctx.root)?;
    files.write(table, &expected)?;
    Ok((format!("Wrote {}.\n", table.display()), 0))
}
