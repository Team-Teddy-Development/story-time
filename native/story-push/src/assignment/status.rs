//! `story assignment status` (ST-173).
//!
//! Status reads the ledger under the assignment lock, then releases the lock before it scans
//! the legacy backlog statuses of every worktree, so a slow or stalled backlog read never keeps
//! another assignment operation from the lock. Because the scan runs unlocked, its answer is
//! reported only if it can be verified: the scan finished within the deadline, and neither the
//! ledger nor the scanned backlog directories changed while it ran. Otherwise status reports
//! ownership verification as unavailable. It never writes the ledger or a story.
use super::{legacy_dirs, legacy_ids_in, liveness, load, lock_state, reply, Ledger};
use crate::Failure;
use serde_json::{json, Value};
use std::{
    fs::{self, File},
    path::{Path, PathBuf},
    sync::mpsc,
    thread,
    time::{Duration, UNIX_EPOCH},
};

/// Overrides the scan deadline in milliseconds.
const TIMEOUT_ENV: &str = "STORY_ASSIGNMENT_STATUS_TIMEOUT_MS";
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(15);

pub(super) fn run(
    lock: File,
    state_dir: &Path,
    path: &Path,
    ledger: Ledger,
    root: &Path,
) -> Result<(String, u8), Failure> {
    let recorded = serde_json::to_vec(&ledger).map_err(|e| e.to_string())?;
    drop(lock);

    let scan = {
        let (root, ledger) = (root.to_owned(), ledger.clone());
        with_deadline(timeout(), move || scan(&root, &ledger))
    };
    let (dirs, before, legacy) = match scan {
        Some(result) => result?,
        None => {
            return Ok(unverified(
                &ledger,
                &format!(
                    "the legacy backlog scan did not finish within {} ms",
                    timeout().as_millis()
                ),
            ))
        }
    };

    let current = {
        let _lock = lock_state(state_dir)?;
        load(path)?
    };
    if serde_json::to_vec(&current).map_err(|e| e.to_string())? != recorded {
        return Ok(unverified(
            &ledger,
            "the assignment ledger changed during the scan",
        ));
    }
    if fingerprint(&dirs)? != before {
        return Ok(unverified(&ledger, "the backlog changed during the scan"));
    }
    let text = reply("status", &ledger, &ledger, None, &legacy, &[], None);
    Ok((with_verification(&text, "verified"), 0))
}

type Scan = (Vec<PathBuf>, Fingerprint, Vec<String>);

fn scan(root: &Path, ledger: &Ledger) -> Result<Scan, String> {
    let dirs = legacy_dirs(root)?;
    let before = fingerprint(&dirs)?;
    let legacy = legacy_ids_in(&dirs, ledger)?;
    Ok((dirs, before, legacy))
}

fn timeout() -> Duration {
    std::env::var(TIMEOUT_ENV)
        .ok()
        .and_then(|ms| ms.parse().ok())
        .map(Duration::from_millis)
        .unwrap_or(DEFAULT_TIMEOUT)
}

/// Runs `work` on its own thread and returns None if it has not finished by the deadline.
/// A stalled read cannot be cancelled; the thread is left behind and ends with the process.
fn with_deadline<T: Send + 'static>(
    limit: Duration,
    work: impl FnOnce() -> T + Send + 'static,
) -> Option<T> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let _ = tx.send(work());
    });
    rx.recv_timeout(limit).ok()
}

/// What a scan read: each story file's name, and for a regular file its length and mtime.
/// Reading metadata never blocks on a stalled file the way reading its content can.
type Fingerprint = Vec<(PathBuf, Option<(u64, u128)>)>;

fn fingerprint(dirs: &[PathBuf]) -> Result<Fingerprint, String> {
    let mut entries = Vec::new();
    for dir in dirs {
        let listing = match fs::read_dir(dir) {
            Ok(listing) => listing,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(format!("{}: {e}", dir.display())),
        };
        for entry in listing {
            let entry = entry.map_err(|e| format!("{}: {e}", dir.display()))?;
            let path = entry.path();
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            let content = meta.is_file().then(|| {
                let modified = meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map_or(0, |d| d.as_nanos());
                (meta.len(), modified)
            });
            entries.push((path, content));
        }
    }
    entries.sort();
    Ok(entries)
}

fn with_verification(text: &str, verification: &str) -> String {
    let mut value: Value = serde_json::from_str(text).expect("assignment replies are JSON");
    value["verification"] = json!(verification);
    format!("{value}\n")
}

/// The recorded owners as status read them, with no legacy list: capacity is unknown, so the
/// reply must not read as free capacity. Exit 1 so a script does not mistake it for a status.
fn unverified(ledger: &Ledger, cause: &str) -> (String, u8) {
    let owners: Vec<_> = ledger
        .claims
        .iter()
        .map(|c| {
            json!({"story_id": c.story_id, "liveness": liveness(&c.process), "state": c.ownership, "worktree": c.worktree})
        })
        .collect();
    let reply = json!({
        "reason": "verification_unavailable",
        "verification": "unavailable",
        "cause": cause,
        "before": ledger,
        "after": ledger,
        "claim": null,
        "legacy_in_progress": null,
        "owners": owners,
        "changes": [],
        "reserved_wip": ledger.claims.len(),
        "preparation": null,
        "legacy_next_action": null,
        "next_action": format!("Ownership could not be verified: {cause}. Treat capacity as unknown, not free capacity: do not claim, release or reset work on this result. Run assignment status again."),
    });
    (format!("{reply}\n"), 1)
}
