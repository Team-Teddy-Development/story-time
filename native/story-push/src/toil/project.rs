//! The adapters that join the pure toil domain to a project on disk: its settings, the ledger
//! files, the playbook directory, and the story files a spike is filed in.

use super::{
    ledger::Ledger,
    repository::{playbooks, FileLedgerRepository, LedgerRepository},
    rules::{self, Facts, ToilFinding},
    settings::ToilSettings,
    spike::{self, Opened, SpikeDraft, SpikeTracker},
};
use crate::{
    config::{self, Flags},
    lenient_story::Js,
    list::{self, CreateError},
    new_story,
};
use serde_json::Value;
use std::{cell::RefCell, fs, path::Path};

pub(crate) fn repository(root: &Path, settings: &Value) -> FileLedgerRepository {
    FileLedgerRepository {
        root: root.to_owned(),
        settings: ToilSettings::from_settings(settings),
    }
}

/// The toil findings of a project, or `None` when it keeps no ledger, no table and no
/// playbooks, so a project that does not track toil lints exactly as before.
pub(crate) fn lint_findings(
    root: &Path,
    settings: &Value,
    stories: &[Js],
) -> Result<Option<Vec<ToilFinding>>, String> {
    let repo = repository(root, settings);
    let loaded = repo.load()?;
    let table = match fs::read_to_string(repo.table_path()) {
        Ok(text) => Some(text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(format!("Could not read {}: {e}", repo.settings.table)),
    };
    let found = playbooks(root, &repo.settings.playbooks)?;
    if loaded.is_none() && table.is_none() && found.is_empty() {
        return Ok(None);
    }
    let ledger = loaded.clone().unwrap_or_default();
    let story_ids: Vec<String> = stories.iter().map(|s| s.get("id").string()).collect();
    let exists = |path: &str| root.join(path).exists();
    Ok(Some(rules::lint(&Facts {
        ledger: &ledger,
        settings: &repo.settings,
        ledger_present: loaded.is_some(),
        playbooks: &found,
        exists: &exists,
        table: table.as_deref(),
        story_ids: &story_ids,
    })))
}

/// The accept gate for a story moving to done: a spike filed for a toil row is accepted only
/// once that row names the removing story or a recorded no. Other stories pass.
pub(crate) fn acceptance(root: &Path, settings: &Value, story: &Js) -> Result<(), String> {
    let Js::Str(task_id) = story.get("toil") else {
        return Ok(());
    };
    let ledger = repository(root, settings).load()?.unwrap_or_default();
    spike::accept_gate(ledger.get(task_id), &story.get("id").string(), task_id)
}

/// [`acceptance`] for a caller that has only the project root, such as `story set`: the
/// settings come from the root's settings file, or the defaults.
pub(crate) fn acceptance_at(root: &Path, story: &Js) -> Result<(), String> {
    if matches!(story.get("toil"), Js::Undefined) {
        return Ok(());
    }
    let file = [config::FILE, config::LEGACY_FILE]
        .into_iter()
        .map(|f| root.join(f))
        .find(|p| p.exists());
    let settings = match file {
        Some(path) => {
            let loaded = config::load(Some(&path.to_string_lossy()))?;
            config::parse(&loaded.raw)?
        }
        None => serde_json::json!({}),
    };
    acceptance(root, &settings, story)
}

/// The context an occurrence is recorded in when `--context` is absent: the tracker
/// repository, else the project directory's name.
pub(crate) fn default_context(root: &Path, settings: &Value) -> String {
    if let Some(repo) = settings["github"]["repo"].as_str() {
        return repo.into();
    }
    if let (Some(owner), Some(repo)) = (
        settings["gitea"]["owner"].as_str(),
        settings["gitea"]["repo"].as_str(),
    ) {
        return format!("{owner}/{repo}");
    }
    root.file_name()
        .map_or_else(|| "local".into(), |n| n.to_string_lossy().into_owned())
}

/// Spike stories filed as `story new` files them, in the backlog directory.
pub(crate) struct BacklogSpikes<'a> {
    pub(crate) dir: &'a Path,
    pub(crate) prefix: &'a str,
    pub(crate) date: &'a str,
    /// The caller's own `story new` arguments, which win over the prefill.
    pub(crate) args: &'a [String],
    pub(crate) created: RefCell<Option<Js>>,
}

impl SpikeTracker for BacklogSpikes<'_> {
    fn is_open(&self, id: &str) -> Result<bool, String> {
        Ok(list::get(self.dir, id)?.is_some_and(|story| {
            !matches!(
                story.get("status").string().as_str(),
                "done" | "split" | "archived"
            )
        }))
    }

    fn create(&self, draft: &SpikeDraft) -> Result<String, String> {
        let given = Flags::parse(self.args).map_err(|f| f.message)?;
        let mut args: Vec<String> = self.args.to_vec();
        let mut add = |flag: &str, value: &str| {
            args.push(format!("--{flag}"));
            args.push(value.to_owned());
        };
        if !given.has("type") {
            add("type", "spike");
        }
        for (flag, value) in [
            ("title", draft.title.as_str()),
            ("question", draft.question.as_str()),
            ("timebox", "1d"),
        ] {
            if !given.has(flag) {
                add(flag, value);
            }
        }
        let mut flags_args = Vec::new();
        for criterion in &draft.exit_criteria {
            flags_args.push("--ac".to_owned());
            flags_args.push(criterion.clone());
        }
        // The prefilled exits come first; the caller's own --ac lines follow them.
        flags_args.extend(args);
        let flags = Flags::parse(&flags_args).map_err(|f| f.message)?;
        let story = new_story::create(
            &flags,
            &[],
            self.dir,
            self.prefix,
            self.date,
            usize::MAX,
            0.0,
        )
        .map_err(|e| match e {
            CreateError::Taken(m) | CreateError::Other(m) => m,
        })?;
        let id = story.get("id").string();
        *self.created.borrow_mut() = Some(story);
        Ok(id)
    }

    fn discard(&self, id: &str) -> Result<(), String> {
        fs::remove_file(self.dir.join(format!("{id}.md"))).map_err(|e| e.to_string())
    }
}

/// `story new --toil <task-id>`: opens the row's spike through the saga and returns the spike
/// story, and whether it was filed now (`false`: the row's spike was already open).
pub(crate) fn new_spike(
    root: &Path,
    settings: &Value,
    tracker: &BacklogSpikes,
    task_id: &str,
) -> Result<(Js, bool), String> {
    let repo = repository(root, settings);
    match spike::open_spike(&repo, tracker, task_id)? {
        Opened::Created(_) => Ok((
            tracker.created.borrow_mut().take().expect("created spike"),
            true,
        )),
        Opened::Existing(id) => list::get(tracker.dir, &id)?
            .map(|story| (story, false))
            .ok_or_else(|| format!("Story {id} not found.")),
    }
}

/// The ledger a read command shows: the file's, or an empty one.
pub(crate) fn ledger(repo: &FileLedgerRepository) -> Result<Ledger, String> {
    Ok(repo.load()?.unwrap_or_default())
}
