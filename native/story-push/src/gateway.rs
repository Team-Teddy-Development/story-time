use crate::github_fields::{self, Field, GithubApi};
use crate::story::ado_args;
use reqwest::blocking::Client;
use reqwest::{Method, StatusCode, Url};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

#[derive(Debug, PartialEq, Eq)]
pub struct Remote {
    pub remote_id: String,
    pub url: String,
}

pub struct Gateway {
    config: Value,
    backend: Backend,
}

enum Backend {
    Github {
        repo: String,
        cli: Cli,
        /// Label names in the repository, listed once per process.
        labels: Option<HashSet<String>>,
        /// The owner's issue fields, listed once per process; `Some(None)` when it has none.
        fields: Option<Option<Vec<Field>>>,
    },
    Ado {
        organization: String,
        project: String,
        process: String,
        cli: Cli,
    },
    Gitea(Gitea),
}

const TRACKER_CLI_TIMEOUT: Duration = Duration::from_secs(120);

/// Whether a failed tracker call can succeed on a later run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorKind {
    /// A timeout, rate limit, server error, network or authentication failure.
    Retryable,
    /// A missing or transferred issue, or a request that can never succeed.
    Permanent,
}

/// A tracker failure with its kind. `message` never contains tracker CLI output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackerError {
    pub kind: ErrorKind,
    pub message: String,
}
impl TrackerError {
    pub(crate) fn permanent(message: impl Into<String>) -> Self {
        Self {
            kind: ErrorKind::Permanent,
            message: message.into(),
        }
    }
    fn retryable(message: impl Into<String>) -> Self {
        Self {
            kind: ErrorKind::Retryable,
            message: message.into(),
        }
    }
}
impl From<TrackerError> for String {
    fn from(error: TrackerError) -> Self {
        error.message
    }
}
/// Errors that do not come from a tracker call (for example a malformed answer) fail the run
/// so that a later run covers the same range again.
impl From<String> for TrackerError {
    fn from(message: String) -> Self {
        Self::retryable(message)
    }
}

/// The kind of a failed tracker CLI call, read from its stderr. The stderr itself is never kept.
fn classify(stderr: &str) -> ErrorKind {
    let server_error = stderr.match_indices("HTTP 5").any(|(i, _)| {
        let digits = &stderr.as_bytes()[i + 6..];
        digits.len() >= 2 && digits[0].is_ascii_digit() && digits[1].is_ascii_digit()
    });
    if stderr.contains("HTTP 429")
        || stderr.to_ascii_lowercase().contains("rate limit")
        || server_error
    {
        ErrorKind::Retryable
    } else if stderr.contains("HTTP 404")
        || stderr.contains("HTTP 410")
        || stderr.contains("Could not resolve to an issue")
    {
        ErrorKind::Permanent
    } else {
        ErrorKind::Retryable
    }
}

/// A tracker error message with its kind read from the message itself.
fn classified(message: String) -> TrackerError {
    TrackerError {
        kind: classify(&message),
        message,
    }
}

pub(crate) struct Cli {
    program: PathBuf,
    root: PathBuf,
    token: Option<(String, String)>,
    timeout: Duration,
}

impl Cli {
    fn uses_github_proxy(&self) -> bool {
        self.token
            .as_ref()
            .is_some_and(|(name, value)| name == "GH_TOKEN" && value == "proxy-injected")
    }

    fn github_rest(
        &self,
        method: &str,
        path: &str,
        data: Option<Value>,
    ) -> Result<Value, TrackerError> {
        let mut args = strings(&["api", "--method", method, path]);
        let body = data.map(|value| value.to_string());
        if body.is_some() {
            args.extend(strings(&["--input", "-"]));
        }
        let out = self.run_classified(&args, body.as_deref())?;
        if method == "DELETE" && out.trim().is_empty() {
            return Ok(Value::Null);
        }
        Ok(parse_json(&out)?)
    }

    fn github_pages(&self, path: &str) -> Result<Vec<Value>, TrackerError> {
        let mut items = Vec::new();
        for page in 1..=10 {
            let delimiter = if path.contains('?') { '&' } else { '?' };
            let list = self.github_rest(
                "GET",
                &format!("{path}{delimiter}per_page=100&page={page}"),
                None,
            )?;
            let batch = list
                .as_array()
                .ok_or_else(|| TrackerError::retryable("GitHub returned an invalid list."))?;
            items.extend(batch.iter().cloned());
            if batch.len() < 100 {
                return Ok(items);
            }
        }
        Err(TrackerError::retryable(
            "GitHub pagination exceeded its safety limit.",
        ))
    }
    /// A `gh` CLI for read-only checks. It inherits `GH_TOKEN` from the environment.
    pub(crate) fn gh(root: &Path) -> Cli {
        Cli {
            program: PathBuf::from("gh"),
            root: root.to_path_buf(),
            token: None,
            timeout: TRACKER_CLI_TIMEOUT,
        }
    }
    pub(crate) fn run(&self, args: &[String], input: Option<&str>) -> Result<String, String> {
        self.run_classified(args, input).map_err(|e| e.message)
    }
    pub(crate) fn run_classified(
        &self,
        args: &[String],
        input: Option<&str>,
    ) -> Result<String, TrackerError> {
        let mut command = Command::new(&self.program);
        command
            .args(args)
            .current_dir(&self.root)
            .stdin(if input.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some((name, value)) = &self.token {
            command.env(name, value);
        }
        let mut child = command.spawn().map_err(|_| {
            TrackerError::retryable("Tracker CLI could not start; check its installation.")
        })?;
        let writer = match (input, child.stdin.take()) {
            (Some(text), Some(mut stdin)) => {
                let text = text.to_owned();
                Some(std::thread::spawn(move || stdin.write_all(text.as_bytes())))
            }
            _ => None,
        };
        let drain = |pipe: Option<Box<dyn Read + Send>>| {
            std::thread::spawn(move || {
                let mut bytes = Vec::new();
                if let Some(mut pipe) = pipe {
                    let _ = pipe.read_to_end(&mut bytes);
                }
                bytes
            })
        };
        let stdout = drain(
            child
                .stdout
                .take()
                .map(|p| Box::new(p) as Box<dyn Read + Send>),
        );
        let stderr = drain(
            child
                .stderr
                .take()
                .map(|p| Box::new(p) as Box<dyn Read + Send>),
        );
        let deadline = std::time::Instant::now() + self.timeout;
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) if std::time::Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(20))
                }
                Ok(None) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    let program = self
                        .program
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    let command: Vec<&str> = std::iter::once(program.as_str())
                        .chain(args.iter().take(2).map(String::as_str))
                        .collect();
                    return Err(TrackerError::retryable(format!(
                        "Tracker CLI `{}` timed out after {}s and was stopped.",
                        command.join(" "),
                        self.timeout.as_secs()
                    )));
                }
                Err(_) => return Err(TrackerError::retryable("Tracker CLI could not be read.")),
            }
        };
        let out = std::process::Output {
            status,
            stdout: stdout.join().unwrap_or_default(),
            stderr: stderr.join().unwrap_or_default(),
        };
        let write_result = writer.map_or(Ok(()), |w| w.join().unwrap_or(Ok(())));
        if !out.status.success() {
            return Err(TrackerError {
                kind: classify(&String::from_utf8_lossy(&out.stderr)),
                message: format!(
                    "Tracker CLI failed (exit {}). Check tracker authentication and repository access.",
                    out.status
                        .code()
                        .map(|n| n.to_string())
                        .unwrap_or_else(|| "signal".into())
                ),
            });
        }
        write_result
            .map_err(|_| TrackerError::retryable("Tracker CLI did not accept its input."))?;
        String::from_utf8(out.stdout)
            .map_err(|_| TrackerError::retryable("Tracker CLI returned invalid UTF-8."))
    }
}

impl Gateway {
    pub fn new(config: &Value, root: &Path) -> Result<Self, String> {
        let root = root
            .canonicalize()
            .map_err(|_| "Could not resolve project root.".to_string())?;
        let root = root.as_path();
        let tracker = required(config, "tracker")?;
        let (variable, file) = match tracker {
            "github" => ("GH_TOKEN", ".github.env"),
            "ado" => ("AZURE_DEVOPS_EXT_PAT", ".ado.env"),
            "gitea" => ("GITEA_TOKEN", ".gitea.env"),
            _ => return Err("Push requires a github, ado, or gitea tracker.".into()),
        };
        let environment = std::env::var(variable).ok().filter(|s| !s.is_empty());
        let stored = if tracker == "gitea" && environment.is_some() {
            None
        } else {
            load_secret(root, file, variable)?
        };
        let token = environment.or(stored);
        if let Some(value) = &token {
            validate_token(value)?;
        }
        let cli = |program: &str| Cli {
            program: PathBuf::from(program),
            root: root.to_path_buf(),
            token: token.clone().map(|value| (variable.into(), value)),
            timeout: TRACKER_CLI_TIMEOUT,
        };
        let backend = match tracker {
            "github" => {
                let repo = required(&config["github"], "repo")?;
                let parts: Vec<_> = repo.split('/').collect();
                if parts.len() != 2 || parts.iter().any(|p| !valid_segment(p)) {
                    return Err("github.repo must be owner/repository.".into());
                }
                Backend::Github {
                    repo: repo.into(),
                    cli: cli("gh"),
                    labels: None,
                    fields: None,
                }
            }
            "ado" => {
                let ado = &config["ado"];
                let organization = validate_base(required(ado, "organization")?)?;
                let project = required(ado, "project")?;
                let process = ado
                    .get("process")
                    .and_then(Value::as_str)
                    .unwrap_or("agile");
                if !["agile", "scrum", "basic"].contains(&process) {
                    return Err("ado.process must be agile, scrum, or basic.".into());
                }
                Backend::Ado {
                    organization,
                    project: project.into(),
                    process: process.into(),
                    cli: cli("az"),
                }
            }
            _ => {
                let gitea = &config["gitea"];
                let base = validate_base(required(gitea, "baseUrl")?)?;
                let owner = required(gitea, "owner")?;
                let repo = required(gitea, "repo")?;
                if !valid_segment(owner) || !valid_segment(repo) {
                    return Err("Gitea owner and repository must be single path segments.".into());
                }
                let token = token.ok_or("No Gitea token. Store one with: story secret set gitea (or export GITEA_TOKEN).")?;
                let client = Client::builder()
                    .redirect(reqwest::redirect::Policy::none())
                    .timeout(Duration::from_secs(30))
                    .build()
                    .map_err(|_| "Could not initialize Gitea HTTP client.".to_string())?;
                Backend::Gitea(Gitea {
                    base,
                    owner: owner.into(),
                    repo: repo.into(),
                    token,
                    client,
                    labels: None,
                    merge: GiteaMergeCache {
                        next_page: Some(1),
                        ..GiteaMergeCache::default()
                    },
                })
            }
        };
        Ok(Self {
            config: config.clone(),
            backend,
        })
    }

    pub fn find(&mut self, story: &Value) -> Result<Option<Remote>, String> {
        let prefix = format!("{}: ", required(story, "id")?);
        let titled = |title: Option<&str>| title.is_some_and(|t| t.starts_with(&prefix));
        let mut found = Vec::new();
        match &mut self.backend {
            Backend::Github { repo, cli, .. } if cli.uses_github_proxy() => {
                let date = required(story, "pending_create")?;
                let date = chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d")
                    .map_err(|_| "Story has an invalid pending publication date.")?;
                let path = format!("repos/{repo}/issues?state=all&since={date}T00%3A00%3A00Z");
                for issue in cli.github_pages(&path)? {
                    if issue.get("pull_request").is_none() && titled(issue["title"].as_str()) {
                        found.push(github_rest_remote(repo, &issue)?);
                    }
                }
            }
            Backend::Github { repo, cli, .. } => {
                let issues = parse_json(&cli.run(
                    &strings(&[
                        "issue",
                        "list",
                        "--repo",
                        repo,
                        "--state",
                        "open",
                        "--limit",
                        "1000",
                        "--json",
                        "number,title",
                    ]),
                    None,
                )?)?;
                let issues = issues
                    .as_array()
                    .ok_or("GitHub returned an invalid issue list.")?;
                if issues.len() >= 1000 {
                    return Err("Too many open GitHub issues to search for an earlier create; link the story by hand.".into());
                }
                for issue in issues {
                    if titled(issue["title"].as_str()) {
                        let id = value_id(&issue["number"])?;
                        found.push(Remote {
                            url: format!("https://github.com/{repo}/issues/{id}"),
                            remote_id: id,
                        });
                    }
                }
            }
            Backend::Ado {
                organization,
                project,
                cli,
                ..
            } => {
                let wiql = format!(
                    "SELECT [System.Id], [System.Title] FROM WorkItems WHERE [System.TeamProject] = '{}' AND [System.Title] CONTAINS '{}'",
                    project.replace('\'', "''"),
                    prefix.trim_end()
                );
                let items = parse_json(&cli.run(
                    &strings(&[
                        "boards",
                        "query",
                        "--org",
                        organization,
                        "--project",
                        project,
                        "--wiql",
                        &wiql,
                        "--output",
                        "json",
                    ]),
                    None,
                )?)?;
                for item in items
                    .as_array()
                    .ok_or("Azure DevOps returned an invalid work item list.")?
                {
                    if titled(item["fields"]["System.Title"].as_str()) {
                        found.push(ado_remote(organization, project, value_id(&item["id"])?));
                    }
                }
            }
            Backend::Gitea(gitea) => {
                for page in 1.. {
                    if page > 10000 {
                        return Err("Gitea issue pagination exceeded its safety limit.".into());
                    }
                    let batch = gitea.api(
                        Method::GET,
                        &format!("/issues?state=open&type=issues&page={page}&limit=50"),
                        None,
                    )?;
                    let batch = batch
                        .as_array()
                        .ok_or("Gitea returned an invalid issue list.")?;
                    if batch.is_empty() {
                        break;
                    }
                    for issue in batch {
                        if titled(issue["title"].as_str()) {
                            found.push(gitea.remote(value_id(&issue["number"])?));
                        }
                    }
                }
            }
        }
        if found.len() > 1 {
            return Err(format!(
                "Found {} open tracker items titled \"{prefix}...\"; link the story to one by hand.",
                found.len()
            ));
        }
        Ok(found.pop())
    }

    pub fn open_issues(&self, limit: usize) -> Result<Vec<Value>, String> {
        let Backend::Gitea(gitea) = &self.backend else {
            return Err("Listing issues is native only for the gitea tracker.".into());
        };
        let mut issues = Vec::new();
        for page in 1.. {
            if issues.len() >= limit {
                break;
            }
            if page > 10000 {
                return Err("Gitea issue pagination exceeded its safety limit.".into());
            }
            let batch = gitea.api(
                Method::GET,
                &format!("/issues?state=open&type=issues&page={page}&limit=50"),
                None,
            )?;
            let batch = batch
                .as_array()
                .ok_or("Gitea returned an invalid issue list.")?;
            if batch.is_empty() {
                break;
            }
            for issue in batch.iter().filter(|i| i["pull_request"].is_null()) {
                let number = value_id(&issue["number"])?;
                let labels: Vec<&str> = issue["labels"]
                    .as_array()
                    .map(|l| l.iter().filter_map(|l| l["name"].as_str()).collect())
                    .unwrap_or_default();
                issues.push(json!({
                    "number": issue["number"],
                    "title": issue["title"].as_str().unwrap_or_default(),
                    "labels": labels,
                    "body": issue["body"].as_str().unwrap_or_default(),
                    "url": gitea.remote(number).url,
                }));
            }
        }
        issues.truncate(limit);
        Ok(issues)
    }

    pub fn create(&mut self, story: &Value) -> Result<Remote, String> {
        let tracker = self.tracker();
        let card = crate::story::tracker_card(story, tracker, &self.config)?;
        match &mut self.backend {
            Backend::Github {
                repo,
                cli,
                labels,
                fields,
            } => {
                let names = card_labels(&card)?;
                ensure_github_labels(cli, repo, labels, &names)?;
                if cli.uses_github_proxy() {
                    let created = cli.github_rest("POST", &format!("repos/{repo}/issues"), Some(json!({
                        "title": required(&card, "title")?, "body": required(&card, "body")?, "labels": names,
                    })))?;
                    let remote = github_rest_remote(repo, &created)?;
                    mirror_fields(cli, repo, fields, &remote.remote_id, story)?;
                    if let Some(reason) = closing(story) {
                        cli.github_rest(
                            "PATCH",
                            &format!("repos/{repo}/issues/{}", remote.remote_id),
                            Some(json!({"state": "closed", "state_reason": rest_reason(reason)})),
                        )?;
                    }
                    return Ok(remote);
                }
                let mut args = strings(&[
                    "issue",
                    "create",
                    "--repo",
                    repo,
                    "--title",
                    required(&card, "title")?,
                    "--body-file",
                    "-",
                ]);
                for name in names {
                    args.extend(strings(&["--label", &name]));
                }
                let out = cli.run(&args, Some(required(&card, "body")?))?;
                let id = github_created_id(&out, repo)?;
                mirror_fields(cli, repo, fields, &id, story)?;
                github_state(cli, repo, &id, closing(story), "OPEN")?;
                Ok(Remote {
                    url: format!("https://github.com/{repo}/issues/{id}"),
                    remote_id: id,
                })
            }
            Backend::Ado {
                organization,
                project,
                process,
                cli,
            } => {
                let (kind, content) = ado_content(&card)?;
                let mut args = strings(&[
                    "boards",
                    "work-item",
                    "create",
                    "--org",
                    organization,
                    "--project",
                    project,
                    "--type",
                    &kind,
                ]);
                args.extend(content);
                args.extend(strings(&["--output", "json"]));
                let value = parse_json(&cli.run(&args, None)?)?;
                let id = value_id(&value["id"])?;
                if let Some(state) = ado_state(story, process) {
                    cli.run(
                        &strings(&[
                            "boards",
                            "work-item",
                            "update",
                            "--id",
                            &id,
                            "--org",
                            organization,
                            "--state",
                            state,
                            "--output",
                            "json",
                        ]),
                        None,
                    )?;
                }
                Ok(ado_remote(organization, project, id))
            }
            Backend::Gitea(gitea) => {
                let names = gitea_labels(&card, story)?;
                let ids = gitea.ensure_labels(&names)?;
                let created = gitea.api(Method::POST, "/issues", Some(json!({"title":required(&card,"title")?,"body":required(&card,"body")?,"labels":ids})))?;
                let id = value_id(&created["number"])?;
                if closing(story).is_some() {
                    gitea.api(
                        Method::PATCH,
                        &format!("/issues/{id}"),
                        Some(json!({"state":"closed"})),
                    )?;
                }
                Ok(gitea.remote(id))
            }
        }
    }

    pub fn update(&mut self, story: &Value) -> Result<Remote, String> {
        let id = value_id(&story["remote"]).map_err(|_| {
            "Story has no valid positive numeric remote item to update.".to_string()
        })?;
        let card = crate::story::tracker_card(story, self.tracker(), &self.config)?;
        match &mut self.backend {
            Backend::Github {
                repo,
                cli,
                labels,
                fields,
            } => Ok(github_update(cli, repo, labels, fields, &id, &card, story)?),
            Backend::Ado {
                organization,
                project,
                process,
                cli,
            } => {
                let (card, tags) = split_ado_tags(&card)?;
                let (_, content) = ado_content(&card)?;
                let mut args = strings(&[
                    "boards",
                    "work-item",
                    "update",
                    "--id",
                    &id,
                    "--org",
                    organization,
                ]);
                args.extend(content);
                if let Some(state) = ado_state(story, process) {
                    args.extend(strings(&["--state", state]));
                }
                args.extend(strings(&["--output", "json"]));
                cli.run(&args, None)?;
                merge_ado_tags(cli, organization, &id, &tags)?;
                Ok(ado_remote(organization, project, id))
            }
            Backend::Gitea(gitea) => {
                let current = gitea.api(Method::GET, &format!("/issues/{id}"), None)?;
                let mut stale = Vec::new();
                let mut present = HashSet::new();
                if let Some(labels) = current.get("labels").filter(|v| !v.is_null()) {
                    for label in labels
                        .as_array()
                        .ok_or("Gitea returned invalid issue labels.")?
                    {
                        let label_id = numeric_id(&label["id"])?;
                        present.insert(label_id);
                        if managed(required(label, "name")?, true) {
                            stale.push(label_id);
                        }
                    }
                }
                let wanted = gitea.ensure_labels(&gitea_labels(&card, story)?)?;
                stale.retain(|label_id| !wanted.contains(label_id));
                let mut missing: Vec<u64> = wanted
                    .into_iter()
                    .filter(|label_id| !present.contains(label_id))
                    .collect();
                missing.sort_unstable();
                missing.dedup();
                gitea.api(Method::PATCH, &format!("/issues/{id}"), Some(json!({"title":required(&card,"title")?,"body":required(&card,"body")?,"state":if closing(story).is_some(){"closed"}else{"open"}})))?;
                // Add and delete only the labels this push changes: replacing the whole set
                // would drop a label that a concurrent push or a person changed after our read.
                if !missing.is_empty() {
                    gitea.api(
                        Method::POST,
                        &format!("/issues/{id}/labels"),
                        Some(json!({"labels":missing})),
                    )?;
                }
                for label_id in stale {
                    gitea.api(
                        Method::DELETE,
                        &format!("/issues/{id}/labels/{label_id}"),
                        None,
                    )?;
                }
                Ok(gitea.remote(id))
            }
        }
    }

    pub fn remove(&mut self, remote_id: &str) -> Result<(), String> {
        let id = validate_id(remote_id)?;
        match &mut self.backend {
            Backend::Github { repo, cli, .. } if cli.uses_github_proxy() => {
                cli.github_rest(
                    "PATCH",
                    &format!("repos/{repo}/issues/{id}"),
                    Some(json!({"state": "closed", "state_reason": "not_planned"})),
                )?;
            }
            Backend::Github { repo, cli, .. } => {
                cli.run(
                    &strings(&[
                        "issue",
                        "close",
                        &id,
                        "--repo",
                        repo,
                        "--reason",
                        "not planned",
                    ]),
                    None,
                )?;
            }
            Backend::Ado {
                organization, cli, ..
            } => {
                cli.run(
                    &strings(&[
                        "boards",
                        "work-item",
                        "delete",
                        "--id",
                        &id,
                        "--org",
                        organization,
                        "--yes",
                    ]),
                    None,
                )?;
            }
            Backend::Gitea(gitea) => {
                let ids = gitea.ensure_labels(&["not-planned".into()])?;
                gitea.api(
                    Method::POST,
                    &format!("/issues/{id}/labels"),
                    Some(json!({"labels":ids})),
                )?;
                gitea.api(
                    Method::PATCH,
                    &format!("/issues/{id}"),
                    Some(json!({"state":"closed"})),
                )?;
            }
        }
        Ok(())
    }

    fn tracker(&self) -> &'static str {
        match self.backend {
            Backend::Github { .. } => "github",
            Backend::Ado { .. } => "ado",
            Backend::Gitea(_) => "gitea",
        }
    }
}

pub(crate) fn gitea_request(
    client: &Client,
    token: &str,
    method: Method,
    url: String,
    body: Option<Value>,
) -> Result<(StatusCode, Value), String> {
    let mut authorization = reqwest::header::HeaderValue::from_str(&format!("token {token}"))
        .map_err(|_| "Invalid Gitea credential.".to_string())?;
    authorization.set_sensitive(true);
    let mut request = client
        .request(method.clone(), url)
        .header(reqwest::header::AUTHORIZATION, authorization)
        .header(reqwest::header::ACCEPT, "application/json");
    if let Some(body) = body {
        request = request.json(&body);
    }
    let response = request
        .send()
        .map_err(|_| format!("Gitea {method} request failed; check endpoint and connectivity."))?;
    let status = response.status();
    if !status.is_success() {
        return Ok((status, Value::Null));
    }
    let mut bytes = Vec::new();
    response
        .take(8 * 1024 * 1024 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "Could not read Gitea response.".to_string())?;
    if bytes.len() > 8 * 1024 * 1024 {
        return Err("Gitea response exceeds size limit.".into());
    }
    let value = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).map_err(|_| "Gitea returned invalid JSON.".to_string())?
    };
    Ok((status, value))
}

struct Gitea {
    base: String,
    owner: String,
    repo: String,
    token: String,
    client: Client,
    labels: Option<HashMap<String, u64>>,
    merge: GiteaMergeCache,
}

/// What `sync-merge` reads from Gitea once per run (ST-157).
#[derive(Default)]
struct GiteaMergeCache {
    /// Closed pull requests read so far, newest update first.
    pulls: Vec<MergedPull>,
    /// The next page of the closed-pull list, or `None` when the list is exhausted.
    next_page: Option<u32>,
    /// The ID of the token's own user (`gitea-actions` is -2).
    user_id: Option<i64>,
}

/// Pages of 50 closed pull requests read at most per run, to find a merge commit.
const GITEA_PULL_PAGES: u32 = 40;

impl Gitea {
    fn request(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> Result<(StatusCode, Value), String> {
        let url = format!(
            "{}/api/v1/repos/{}/{}{}",
            self.base, self.owner, self.repo, path
        );
        self.request_url(method, url, body)
    }

    fn request_url(
        &self,
        method: Method,
        url: String,
        body: Option<Value>,
    ) -> Result<(StatusCode, Value), String> {
        gitea_request(&self.client, &self.token, method, url, body)
    }

    fn api(&self, method: Method, path: &str, body: Option<Value>) -> Result<Value, String> {
        let (status, value) = self.request(method.clone(), path, body)?;
        if !status.is_success() {
            return Err(format!("Gitea {method} failed: HTTP {}.", status.as_u16()));
        }
        Ok(value)
    }

    /// A classified `api` call, for `sync-merge`.
    fn merge_api(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> Result<Value, TrackerError> {
        self.api(method, path, body).map_err(classified)
    }

    /// The merged pull requests whose merge commit is `sha`. Reads the closed-pull list a page
    /// at a time and keeps what it read, because Gitea 1.21 has no commit-to-pull endpoint.
    fn merged_pulls(&mut self, sha: &str) -> Result<Vec<MergedPull>, TrackerError> {
        loop {
            let found: Vec<_> = self
                .merge
                .pulls
                .iter()
                .filter(|p| p.merge_commit_sha.as_deref() == Some(sha))
                .cloned()
                .collect();
            let Some(page) = self.merge.next_page else {
                return Ok(found);
            };
            if !found.is_empty() {
                return Ok(found);
            }
            let batch = self.merge_api(
                Method::GET,
                &format!("/pulls?state=closed&sort=recentupdate&page={page}&limit=50"),
                None,
            )?;
            let batch = batch.as_array().ok_or_else(|| {
                TrackerError::from("Gitea returned an invalid pull list.".to_string())
            })?;
            self.merge.next_page =
                (!batch.is_empty() && page < GITEA_PULL_PAGES).then_some(page + 1);
            self.merge.pulls.extend(batch.iter().filter_map(|p| {
                Some(MergedPull {
                    number: p["number"].as_u64()?,
                    body: p["body"].as_str().unwrap_or("").to_string(),
                    base: p["base"]["ref"].as_str().unwrap_or("").to_string(),
                    merged: p["merged"].as_bool().unwrap_or(false),
                    merge_commit_sha: p["merge_commit_sha"].as_str().map(str::to_string),
                })
            }));
        }
    }

    /// Posts `body` and `marker` on issue `n` unless the token's own user already posted a
    /// comment with a line equal to `marker`. Comments by anyone else never count.
    fn comment_once(
        &mut self,
        n: u64,
        marker: &str,
        body: &str,
    ) -> Result<CommentOutcome, TrackerError> {
        let me = match self.merge.user_id {
            Some(id) => id,
            None => {
                let (status, user) =
                    self.request_url(Method::GET, format!("{}/api/v1/user", self.base), None)?;
                if !status.is_success() {
                    return Err(classified(format!(
                        "Gitea GET user failed: HTTP {}.",
                        status.as_u16()
                    )));
                }
                let id = user["id"].as_i64().ok_or_else(|| {
                    TrackerError::from("Gitea returned an invalid user.".to_string())
                })?;
                self.merge.user_id = Some(id);
                id
            }
        };
        let comments = self.merge_api(Method::GET, &format!("/issues/{n}/comments"), None)?;
        let comments = comments.as_array().ok_or_else(|| {
            TrackerError::from("Gitea returned an invalid comment list.".to_string())
        })?;
        let posted = comments.iter().any(|c| {
            c["user"]["id"].as_i64() == Some(me)
                && c["body"]
                    .as_str()
                    .unwrap_or("")
                    .lines()
                    .any(|l| l.trim() == marker)
        });
        if posted {
            return Ok(CommentOutcome::Existing);
        }
        self.merge_api(
            Method::POST,
            &format!("/issues/{n}/comments"),
            Some(json!({"body": format!("{body}\n{marker}")})),
        )?;
        Ok(CommentOutcome::Posted)
    }

    fn load_labels(&mut self) -> Result<(), String> {
        let mut ids = HashMap::new();
        for page in 1..=10000 {
            let batch = self.api(Method::GET, &format!("/labels?page={page}&limit=50"), None)?;
            let batch = batch
                .as_array()
                .ok_or("Gitea returned invalid repository labels.")?;
            if batch.is_empty() {
                self.labels = Some(ids);
                return Ok(());
            }
            for label in batch {
                ids.insert(required(label, "name")?.into(), numeric_id(&label["id"])?);
            }
        }
        Err("Gitea label pagination exceeded its safety limit.".into())
    }

    fn ensure_labels(&mut self, names: &[String]) -> Result<Vec<u64>, String> {
        if self.labels.is_none() {
            self.load_labels()?;
        }
        for name in names {
            if self.labels.as_ref().is_some_and(|m| m.contains_key(name)) {
                continue;
            }
            let (status, label) = self.request(
                Method::POST,
                "/labels",
                Some(json!({"name":name,"color":"#ededed"})),
            )?;
            if status == StatusCode::CONFLICT || status == StatusCode::UNPROCESSABLE_ENTITY {
                self.load_labels()?;
                if self.labels.as_ref().is_some_and(|m| m.contains_key(name)) {
                    continue;
                }
            }
            if !status.is_success() {
                return Err(format!(
                    "Gitea POST label failed: HTTP {}.",
                    status.as_u16()
                ));
            }
            if required(&label, "name")? != name {
                return Err("Gitea returned an unexpected label name.".into());
            }
            let id = numeric_id(&label["id"])?;
            self.labels
                .as_mut()
                .ok_or("Gitea label cache unavailable.")?
                .insert(name.clone(), id);
        }
        names
            .iter()
            .map(|n| {
                self.labels
                    .as_ref()
                    .and_then(|m| m.get(n))
                    .copied()
                    .ok_or_else(|| "Gitea label missing after creation.".into())
            })
            .collect()
    }

    fn remote(&self, id: String) -> Remote {
        Remote {
            url: format!("{}/{}/{}/issues/{id}", self.base, self.owner, self.repo),
            remote_id: id,
        }
    }
}

fn required<'a>(value: &'a Value, field: &str) -> Result<&'a str, String> {
    value
        .get(field)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("Missing or invalid {field}."))
}
fn strings(values: &[&str]) -> Vec<String> {
    values.iter().map(|v| (*v).into()).collect()
}
fn parse_json(text: &str) -> Result<Value, String> {
    serde_json::from_str(text).map_err(|_| "Tracker CLI returned invalid JSON.".into())
}
fn validate_id(id: &str) -> Result<String, String> {
    if id.is_empty()
        || !id.bytes().all(|b| b.is_ascii_digit())
        || id.parse::<u64>().ok().filter(|n| *n > 0).is_none()
    {
        return Err("Remote ID must be a positive numeric identifier.".into());
    }
    Ok(id.into())
}
fn value_id(value: &Value) -> Result<String, String> {
    match value {
        Value::String(s) => validate_id(s),
        Value::Number(n) => validate_id(&n.to_string()),
        _ => Err("Tracker returned no valid remote ID.".into()),
    }
}
fn numeric_id(value: &Value) -> Result<u64, String> {
    value
        .as_u64()
        .filter(|n| *n > 0)
        .ok_or_else(|| "Gitea returned an invalid numeric label ID.".into())
}
fn valid_segment(s: &str) -> bool {
    !s.is_empty()
        && s != "."
        && s != ".."
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}
fn validate_base(base: &str) -> Result<String, String> {
    let url = Url::parse(base).map_err(|_| "Invalid tracker base URL.".to_string())?;
    if !["http", "https"].contains(&url.scheme())
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(
            "Tracker base URL requires HTTP(S), a host, and no credentials, query, or fragment."
                .into(),
        );
    }
    Ok(base.trim_end_matches('/').into())
}
fn closing(story: &Value) -> Option<&'static str> {
    match story["status"].as_str() {
        Some("done") => Some("completed"),
        Some("archived" | "split") => Some("not planned"),
        _ => None,
    }
}
fn managed(name: &str, gitea: bool) -> bool {
    ["story", "spike", "bug", "chore", "blocked"].contains(&name)
        || (gitea && name == "not-planned")
        || ["size:", "value:", "epic:", "feature:"]
            .iter()
            .any(|prefix| name.starts_with(prefix))
}
fn card_labels(card: &Value) -> Result<Vec<String>, String> {
    card["labels"]
        .as_array()
        .ok_or("Rendered issue has invalid labels.")?
        .iter()
        .map(|v| {
            v.as_str()
                .map(String::from)
                .ok_or_else(|| "Rendered issue has invalid label.".into())
        })
        .collect()
}
fn named_labels(issue: &Value) -> Result<Vec<String>, String> {
    issue["labels"]
        .as_array()
        .ok_or("Tracker returned invalid issue labels.")?
        .iter()
        .map(|v| Ok(required(v, "name")?.into()))
        .collect()
}
fn gitea_labels(card: &Value, story: &Value) -> Result<Vec<String>, String> {
    let mut names = card_labels(card)?;
    if closing(story) == Some("not planned") {
        names.push("not-planned".into());
    }
    Ok(names)
}
/// The fixed color for a label that story-time creates, by label family.
fn github_label_color(name: &str) -> &'static str {
    match name.split_once(':').map(|(family, _)| family) {
        Some("size") => "c5def5",
        Some("value") => "fbca04",
        Some("epic") => "5319e7",
        Some("feature") => "d4c5f9",
        _ if ["story", "spike", "bug", "chore"].contains(&name) => "0e8a16",
        _ => "ededed",
    }
}
/// Creates only the labels the repository lacks. An existing label is never
/// edited, so its color stays as the team set it.
fn ensure_github_labels(
    cli: &Cli,
    repo: &str,
    known: &mut Option<HashSet<String>>,
    names: &[String],
) -> Result<(), TrackerError> {
    let known = match known {
        Some(known) => known,
        None if cli.uses_github_proxy() => {
            let listed = cli.github_pages(&format!("repos/{repo}/labels"))?;
            known.insert(
                named_labels(&json!({ "labels": listed }))?
                    .into_iter()
                    .collect(),
            )
        }
        None => {
            let out = cli.run_classified(
                &strings(&[
                    "label", "list", "--repo", repo, "--limit", "1000", "--json", "name",
                ]),
                None,
            )?;
            let listed: Value = serde_json::from_str(&out)
                .map_err(|_| "Tracker returned invalid label list.".to_string())?;
            known.insert(
                named_labels(&json!({ "labels": listed }))?
                    .into_iter()
                    .collect(),
            )
        }
    };
    for name in names {
        if !known.contains(name) && cli.uses_github_proxy() {
            cli.github_rest(
                "POST",
                &format!("repos/{repo}/labels"),
                Some(json!({"name": name, "color": github_label_color(name)})),
            )?;
            known.insert(name.clone());
        } else if !known.contains(name) {
            cli.run_classified(
                &strings(&[
                    "label",
                    "create",
                    name,
                    "--repo",
                    repo,
                    "--color",
                    github_label_color(name),
                ]),
                None,
            )?;
            known.insert(name.clone());
        }
    }
    Ok(())
}
/// Mirrors a card to its GitHub issue: title, body, managed labels, then open or closed state.
fn github_update(
    cli: &Cli,
    repo: &str,
    labels: &mut Option<HashSet<String>>,
    fields: &mut Option<Option<Vec<Field>>>,
    id: &str,
    card: &Value,
    story: &Value,
) -> Result<Remote, TrackerError> {
    if cli.uses_github_proxy() {
        let remote = github_rest_update(cli, repo, labels, id, card, story)?;
        mirror_fields(cli, repo, fields, id, story)?;
        return Ok(remote);
    }
    let current = parse_json(&cli.run_classified(
        &strings(&[
            "issue",
            "view",
            id,
            "--repo",
            repo,
            "--json",
            "labels,state,url",
        ]),
        None,
    )?)?;
    if let Some(url) = current["url"].as_str() {
        let at = |kind: &str| {
            url.to_ascii_lowercase()
                .starts_with(&format!("https://github.com/{repo}/{kind}/").to_ascii_lowercase())
        };
        if at("pull") {
            return Err(TrackerError::permanent(pull_request_remote(id)));
        }
        if !at("issues") {
            return Err(TrackerError::permanent(format!(
                "Issue {id} was transferred out of {repo}."
            )));
        }
    }
    let current_labels = named_labels(&current)?;
    let state = required(&current, "state")?;
    if !["OPEN", "CLOSED"].contains(&state) {
        return Err(TrackerError::retryable(
            "GitHub returned an invalid issue state.",
        ));
    }
    let names = card_labels(card).map_err(TrackerError::permanent)?;
    ensure_github_labels(cli, repo, labels, &names)?;
    let title = required(card, "title").map_err(TrackerError::permanent)?;
    let mut args = strings(&[
        "issue",
        "edit",
        id,
        "--repo",
        repo,
        "--title",
        title,
        "--body-file",
        "-",
    ]);
    for name in &names {
        args.extend(strings(&["--add-label", name]));
    }
    for name in current_labels {
        if managed(&name, false) && !names.contains(&name) {
            args.extend(strings(&["--remove-label", &name]));
        }
    }
    let body = required(card, "body").map_err(TrackerError::permanent)?;
    cli.run_classified(&args, Some(body))?;
    mirror_fields(cli, repo, fields, id, story)?;
    github_state(cli, repo, id, closing(story), state)?;
    Ok(Remote {
        url: format!("https://github.com/{repo}/issues/{id}"),
        remote_id: id.to_string(),
    })
}

impl GithubApi for Cli {
    fn rest(&self, method: &str, path: &str, body: Option<Value>) -> Result<Value, TrackerError> {
        self.github_rest(method, path, body)
    }
}

/// Mirrors a placed story's epic and feature names into the owner's `Epic` and `Feature`
/// issue fields. Only stories with a `feature` were placed from the taxonomy, so an
/// epic-only story keeps labels only and never fails on a legacy epic id. A failure to list
/// the fields (for example a token without `read:org`) warns once and keeps labels only,
/// so pushes that work today keep working.
fn mirror_fields(
    cli: &Cli,
    repo: &str,
    cache: &mut Option<Option<Vec<Field>>>,
    issue: &str,
    story: &Value,
) -> Result<(), TrackerError> {
    let text = |key: &str| story[key].as_str().map(str::trim).filter(|s| !s.is_empty());
    let Some(feature) = text("feature") else {
        return Ok(());
    };
    if cache.is_none() {
        let owner = repo.split('/').next().unwrap_or_default();
        *cache = Some(match github_fields::org_fields(cli, owner) {
            Ok(fields) => fields,
            Err(_) => {
                eprintln!("story push: could not list the {owner} issue fields; epic and feature are mirrored as labels only.");
                None
            }
        });
    }
    match cache {
        Some(Some(fields)) => {
            github_fields::mirror(cli, repo, issue, fields, text("epic"), Some(feature))
        }
        _ => Ok(()),
    }
}

/// ST-209: a card linked to a pull request is a wrong link, not a transferred issue.
fn pull_request_remote(id: &str) -> String {
    format!("Remote #{id} names a pull request, not an issue. Link the card to its issue.")
}

fn github_rest_remote(repo: &str, issue: &Value) -> Result<Remote, TrackerError> {
    if issue.get("pull_request").is_some() {
        let id = value_id(&issue["number"]).unwrap_or_default();
        return Err(TrackerError::permanent(pull_request_remote(&id)));
    }
    let id = value_id(&issue["number"])?;
    let url = format!("https://github.com/{repo}/issues/{id}");
    if !issue["html_url"]
        .as_str()
        .is_some_and(|actual| actual.eq_ignore_ascii_case(&url))
    {
        return Err(TrackerError::permanent(
            "GitHub returned an issue outside the configured repository.",
        ));
    }
    Ok(Remote { url, remote_id: id })
}

fn rest_reason(reason: &str) -> &str {
    if reason == "completed" {
        "completed"
    } else {
        "not_planned"
    }
}

fn github_rest_update(
    cli: &Cli,
    repo: &str,
    labels: &mut Option<HashSet<String>>,
    id: &str,
    card: &Value,
    story: &Value,
) -> Result<Remote, TrackerError> {
    let path = format!("repos/{repo}/issues/{id}");
    let current = cli.github_rest("GET", &path, None)?;
    let remote = github_rest_remote(repo, &current)?;
    let prefix = format!("{}: ", required(story, "id")?);
    if remote.remote_id != id
        || !current["title"]
            .as_str()
            .is_some_and(|title| title.starts_with(&prefix))
    {
        return Err(TrackerError::permanent(
            "The configured GitHub issue does not belong to this story.",
        ));
    }
    let current_labels = named_labels(&current)?;
    let wanted = card_labels(card)?;
    ensure_github_labels(cli, repo, labels, &wanted)?;
    let reason = closing(story);
    let mut update = json!({"title": required(card, "title")?, "body": required(card, "body")?, "state": if reason.is_some() {"closed"} else {"open"}});
    if let Some(reason) = reason {
        update["state_reason"] = json!(rest_reason(reason));
    }
    cli.github_rest("PATCH", &path, Some(update))?;
    let missing: Vec<_> = wanted
        .iter()
        .filter(|name| !current_labels.contains(name))
        .collect();
    if !missing.is_empty() {
        cli.github_rest(
            "POST",
            &format!("{path}/labels"),
            Some(json!({"labels": missing})),
        )?;
    }
    for name in current_labels
        .iter()
        .filter(|name| managed(name, false) && !wanted.contains(name))
    {
        cli.github_rest(
            "DELETE",
            &format!("{path}/labels/{}", encode_component(name)),
            None,
        )?;
    }
    Ok(remote)
}

/// One pull request that GitHub lists for a commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MergedPull {
    pub(crate) number: u64,
    pub(crate) body: String,
    pub(crate) base: String,
    pub(crate) merged: bool,
    pub(crate) merge_commit_sha: Option<String>,
}

/// Whether `comment_once` posted a comment or found one with its marker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CommentOutcome {
    Posted,
    Existing,
}

/// The numeric user ID of `github-actions[bot]`, the author of `GITHUB_TOKEN` comments.
pub(crate) const ACTIONS_BOT_ID: u64 = 41898282;

impl Gateway {
    fn github_parts(&mut self) -> Result<(&str, &Cli, &mut Option<HashSet<String>>), TrackerError> {
        match &mut self.backend {
            Backend::Github {
                repo, cli, labels, ..
            } => Ok((repo.as_str(), &*cli, labels)),
            _ => Err(TrackerError::permanent("unsupported tracker")),
        }
    }

    /// `story group --sync-fields`: makes the owner's `Epic` and `Feature` single-select issue
    /// fields hold every taxonomy name. Needs an organization admin token.
    pub(crate) fn sync_issue_fields(
        &mut self,
        epics: &[String],
        features: &[String],
    ) -> Result<(String, Vec<github_fields::Change>), String> {
        let Backend::Github {
            repo, cli, fields, ..
        } = &mut self.backend
        else {
            return Err("unsupported tracker".into());
        };
        let owner = repo.split('/').next().unwrap_or_default().to_owned();
        let changes = github_fields::sync(cli, &owner, epics, features).map_err(String::from)?;
        *fields = None;
        Ok((owner, changes))
    }

    /// The configured repository, `owner/name`, for GitHub and Gitea.
    /// One issue of a Gitea tracker, as `GET /repos/{owner}/{repo}/issues/{n}` returns it. A
    /// pull request is an issue there, with `pull_request` set (ST-161, `check-pr`).
    pub(crate) fn gitea_issue(&self, n: u64) -> Result<Value, String> {
        match &self.backend {
            Backend::Gitea(gitea) => gitea.api(Method::GET, &format!("/issues/{n}"), None),
            _ => Err("The tracker is not Gitea.".into()),
        }
    }

    pub(crate) fn repo_name(&self) -> Option<String> {
        match &self.backend {
            Backend::Github { repo, .. } => Some(repo.clone()),
            Backend::Gitea(gitea) => Some(format!("{}/{}", gitea.owner, gitea.repo)),
            Backend::Ado { .. } => None,
        }
    }

    /// `update` with a classified error, for `sync-merge`.
    pub(crate) fn update_classified(&mut self, story: &Value) -> Result<Remote, TrackerError> {
        let id = value_id(&story["remote"]).map_err(|_| {
            TrackerError::permanent("Story has no valid positive numeric remote item to update.")
        })?;
        if matches!(self.backend, Backend::Gitea(_)) {
            return self.update(story).map_err(classified);
        }
        let card = crate::story::tracker_card(story, self.tracker(), &self.config)
            .map_err(TrackerError::permanent)?;
        let Backend::Github {
            repo,
            cli,
            labels,
            fields,
        } = &mut self.backend
        else {
            return Err(TrackerError::permanent("unsupported tracker"));
        };
        github_update(cli, repo, labels, fields, &id, &card, story)
    }

    /// The head commit of the last successful push-triggered run of `workflow` on `branch`.
    pub(crate) fn last_success(
        &mut self,
        workflow: &str,
        branch: &str,
    ) -> Result<Option<String>, TrackerError> {
        if matches!(self.backend, Backend::Gitea(_)) {
            return Err(TrackerError::permanent(
                "Gitea has no run history API; pass --from.",
            ));
        }
        let (repo, cli, _) = self.github_parts()?;
        let out = cli.run_classified(
            &strings(&[
                "run",
                "list",
                "--repo",
                repo,
                "--workflow",
                workflow,
                "--branch",
                branch,
                "--event",
                "push",
                "--status",
                "success",
                "--limit",
                "1",
                "--json",
                "headSha",
            ]),
            None,
        )?;
        let runs = parse_json(&out)?;
        Ok(runs
            .as_array()
            .and_then(|runs| runs.first())
            .and_then(|run| run["headSha"].as_str())
            .map(str::to_string))
    }

    /// The pull requests GitHub associates with `sha`, unfiltered.
    pub(crate) fn pulls_for_commit(&mut self, sha: &str) -> Result<Vec<MergedPull>, TrackerError> {
        if let Backend::Gitea(gitea) = &mut self.backend {
            return gitea.merged_pulls(sha);
        }
        let (repo, cli, _) = self.github_parts()?;
        let out = cli.run_classified(
            &strings(&["api", &format!("repos/{repo}/commits/{sha}/pulls")]),
            None,
        )?;
        let pulls = parse_json(&out)?;
        Ok(pulls
            .as_array()
            .map(|pulls| {
                pulls
                    .iter()
                    .filter_map(|p| {
                        Some(MergedPull {
                            number: p["number"].as_u64()?,
                            body: p["body"].as_str().unwrap_or("").to_string(),
                            base: p["base"]["ref"].as_str().unwrap_or("").to_string(),
                            merged: p["merged_at"].is_string(),
                            merge_commit_sha: p["merge_commit_sha"].as_str().map(str::to_string),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default())
    }

    /// The repository's default branch.
    pub(crate) fn default_branch(&mut self) -> Result<String, TrackerError> {
        if let Backend::Gitea(gitea) = &self.backend {
            let repo = gitea.merge_api(Method::GET, "", None)?;
            return repo["default_branch"]
                .as_str()
                .map(str::to_string)
                .ok_or_else(|| {
                    TrackerError::from("Gitea returned an invalid repository.".to_string())
                });
        }
        let (repo, cli, _) = self.github_parts()?;
        let out = cli.run_classified(
            &strings(&[
                "repo",
                "view",
                repo,
                "--json",
                "defaultBranchRef",
                "--jq",
                ".defaultBranchRef.name",
            ]),
            None,
        )?;
        Ok(out.trim().to_string())
    }

    /// Posts `body` and `marker` on issue `n` unless `github-actions[bot]` already posted a
    /// comment with a line equal to `marker`. Comments by anyone else never count.
    pub(crate) fn comment_once(
        &mut self,
        n: u64,
        marker: &str,
        body: &str,
    ) -> Result<CommentOutcome, TrackerError> {
        if let Backend::Gitea(gitea) = &mut self.backend {
            return gitea.comment_once(n, marker, body);
        }
        let (repo, cli, _) = self.github_parts()?;
        let out = cli.run_classified(
            &strings(&[
                "api",
                "--paginate",
                &format!("repos/{repo}/issues/{n}/comments"),
                "--jq",
                ".[] | [.user.id, .body] | @json",
            ]),
            None,
        )?;
        for line in out.lines().filter(|l| !l.trim().is_empty()) {
            let comment = parse_json(line)?;
            let author = comment[0].as_u64();
            let text = comment[1].as_str().unwrap_or("");
            if author == Some(ACTIONS_BOT_ID) && text.lines().any(|l| l.trim() == marker) {
                return Ok(CommentOutcome::Existing);
            }
        }
        cli.run_classified(
            &strings(&[
                "issue",
                "comment",
                &n.to_string(),
                "--repo",
                repo,
                "--body-file",
                "-",
            ]),
            Some(&format!("{body}\n{marker}")),
        )?;
        Ok(CommentOutcome::Posted)
    }
}

fn github_created_id(out: &str, repo: &str) -> Result<String, String> {
    let prefix = format!("https://github.com/{repo}/issues/");
    for word in out.split_whitespace() {
        if let Some(id) = word.strip_prefix(&prefix) {
            return validate_id(id);
        }
    }
    Err("gh issue create did not return an issue URL for the configured repository.".into())
}
fn github_state(
    cli: &Cli,
    repo: &str,
    id: &str,
    reason: Option<&str>,
    current: &str,
) -> Result<(), TrackerError> {
    if let Some(reason) = reason {
        if current == "OPEN" {
            cli.run_classified(
                &strings(&["issue", "close", id, "--repo", repo, "--reason", reason]),
                None,
            )?;
        }
    } else if current == "CLOSED" {
        cli.run_classified(&strings(&["issue", "reopen", id, "--repo", repo]), None)?;
    }
    Ok(())
}
fn ado_state(story: &Value, process: &str) -> Option<&'static str> {
    match (closing(story), process) {
        (Some("completed"), "agile") => Some("Closed"),
        (Some("not planned"), "agile" | "scrum") => Some("Removed"),
        (Some(_), _) => Some("Done"),
        _ => None,
    }
}
fn split_ado_tags(card: &Value) -> Result<(Value, Vec<String>), String> {
    let mut card = card.clone();
    let fields = card["fields"]
        .as_array_mut()
        .ok_or("Rendered ADO card has invalid fields.")?;
    let mut tags = String::new();
    fields.retain(|field| {
        if field["ref"] != "System.Tags" {
            return true;
        }
        tags = field["value"].as_str().unwrap_or_default().to_string();
        false
    });
    Ok((card, ado_tag_list(&tags)))
}
fn ado_tag_list(tags: &str) -> Vec<String> {
    tags.split(';')
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(String::from)
        .collect()
}
fn read_ado_tags(cli: &Cli, organization: &str, id: &str) -> Result<(u64, Vec<String>), String> {
    let item = parse_json(&cli.run(
        &strings(&[
            "boards",
            "work-item",
            "show",
            "--id",
            id,
            "--org",
            organization,
            "--fields",
            "System.Tags",
            "--output",
            "json",
        ]),
        None,
    )?)?;
    let rev = item["rev"]
        .as_u64()
        .ok_or("Azure DevOps returned a work item without a revision.")?;
    Ok((
        rev,
        ado_tag_list(item["fields"]["System.Tags"].as_str().unwrap_or_default()),
    ))
}
const ADO_TAG_ATTEMPTS: usize = 5;
// Applies this push's tag change (story-time tags it adds or drops, judged against its
// first read) to the latest tags, guarded by the work item revision. A plain
// `System.Tags=` field update replaces the whole set and would drop a tag that a
// concurrent push or a person changed after our read.
fn merge_ado_tags(
    cli: &Cli,
    organization: &str,
    id: &str,
    wanted: &[String],
) -> Result<(), String> {
    let has = |tags: &[String], tag: &str| tags.iter().any(|t| t.eq_ignore_ascii_case(tag));
    let (mut rev, mut current) = read_ado_tags(cli, organization, id)?;
    let add: Vec<String> = wanted
        .iter()
        .filter(|t| !has(&current, t))
        .cloned()
        .collect();
    let drop: Vec<String> = current
        .iter()
        .filter(|t| managed(&t.to_ascii_lowercase(), false) && !has(wanted, t))
        .cloned()
        .collect();
    for _ in 0..ADO_TAG_ATTEMPTS {
        let mut next: Vec<String> = current.iter().filter(|t| !has(&drop, t)).cloned().collect();
        for tag in &add {
            if !has(&next, tag) {
                next.push(tag.clone());
            }
        }
        if next == current {
            return Ok(());
        }
        let patch = json!([
            {"op":"test","path":"/rev","value":rev},
            {"op":"add","path":"/fields/System.Tags","value":next.join("; ")}
        ]);
        let written = with_temp_file(&patch.to_string(), |path| {
            cli.run(
                &strings(&[
                    "devops",
                    "invoke",
                    "--org",
                    organization,
                    "--area",
                    "wit",
                    "--resource",
                    "workItems",
                    "--route-parameters",
                    &format!("id={id}"),
                    "--http-method",
                    "PATCH",
                    "--media-type",
                    "application/json-patch+json",
                    "--api-version",
                    "7.1",
                    "--in-file",
                    path,
                    "--output",
                    "json",
                ]),
                None,
            )
        });
        let Err(error) = written else {
            return Ok(());
        };
        let (fresh, tags) = read_ado_tags(cli, organization, id)?;
        if fresh == rev {
            return Err(error);
        }
        (rev, current) = (fresh, tags);
    }
    Err(format!(
        "Azure DevOps work item {id} kept changing during {ADO_TAG_ATTEMPTS} tag updates; push it again."
    ))
}
fn with_temp_file<T>(text: &str, run: impl FnOnce(&str) -> Result<T, String>) -> Result<T, String> {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let path = std::env::temp_dir().join(format!(
        "story-push-{}-{}.json",
        std::process::id(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let written = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .and_then(|mut file| file.write_all(text.as_bytes()));
    if written.is_err() {
        let _ = fs::remove_file(&path);
        return Err("Could not write the tracker request file.".into());
    }
    let result = run(&path.to_string_lossy());
    let _ = fs::remove_file(&path);
    result
}
fn encode_component(value: &str) -> String {
    let mut out = String::new();
    for b in value.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}
fn ado_remote(org: &str, project: &str, id: String) -> Remote {
    Remote {
        url: format!("{}/{}/_workitems/edit/{id}", org, encode_component(project)),
        remote_id: id,
    }
}
fn ado_content(card: &Value) -> Result<(String, Vec<String>), String> {
    let a = ado_args(card)?;
    let mut args = vec!["--title".to_owned(), a.title];
    for (flag, value) in [
        ("--description", a.description),
        ("--area", a.area),
        ("--iteration", a.iteration),
    ] {
        if let Some(value) = value {
            args.extend([flag.to_owned(), value]);
        }
    }
    if !a.fields.is_empty() {
        args.push("--fields".into());
        args.extend(a.fields);
    }
    Ok((a.kind, args))
}

fn validate_token(token: &str) -> Result<(), String> {
    if token.is_empty() || token.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(
            "Tracker credential is empty or contains whitespace/control characters.".into(),
        );
    }
    Ok(())
}
fn load_secret(root: &Path, filename: &str, variable: &str) -> Result<Option<String>, String> {
    let dir = root.join(".story-time");
    if let Ok(meta) = fs::symlink_metadata(&dir) {
        if meta.file_type().is_symlink() || !meta.is_dir() {
            return Err("Secret directory must be a real directory, not a symlink.".into());
        }
    }
    let path = dir.join(filename);
    let meta = match fs::symlink_metadata(&path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err("Could not inspect tracker secret file.".into()),
    };
    if !meta.is_file() || meta.file_type().is_symlink() {
        return Err("Tracker secret must be a regular file, not a symlink.".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.mode() & 0o077 != 0 {
            return Err(
                "Tracker secret has unsafe permissions; run chmod 600 on its .story-time env file."
                    .into(),
            );
        }
    }
    let repository = Command::new("git")
        .args(["rev-parse", "--is-inside-work-tree"])
        .current_dir(root)
        .output()
        .map_err(|_| "Could not verify whether tracker secret is tracked by git.".to_string())?;
    if repository.status.success() {
        let tracked = Command::new("git")
            .args(["ls-files", "--stage", "--"])
            .arg(&path)
            .current_dir(root)
            .output()
            .map_err(|_| "Could not check tracker secret in git.".to_string())?;
        if !tracked.status.success() {
            return Err("Could not check tracker secret in git.".into());
        }
        if !tracked.stdout.is_empty() {
            return Err(
                "Tracker secret is committed to git; rotate it, then remove it from the git index."
                    .into(),
            );
        }
    } else if !String::from_utf8_lossy(&repository.stderr).contains("not a git repository") {
        return Err("Could not verify tracker secret git status.".into());
    }
    let file = File::open(&path).map_err(|_| "Could not open tracker secret file.".to_string())?;
    let opened = file
        .metadata()
        .map_err(|_| "Could not inspect opened tracker secret.".to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if opened.ino() != meta.ino() || opened.dev() != meta.dev() || opened.mode() & 0o077 != 0 {
            return Err("Tracker secret changed while opening it.".into());
        }
    }
    let mut text = String::new();
    file.take(65537)
        .read_to_string(&mut text)
        .map_err(|_| "Could not read tracker secret file.".to_string())?;
    if text.len() > 65536 {
        return Err("Tracker secret file exceeds size limit.".into());
    }
    let mut token = None;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('#') || line.is_empty() {
            continue;
        }
        if let Some((key, value)) = line.split_once('=') {
            if key.trim() == variable {
                let mut value = value.trim();
                if value.len() >= 2
                    && ((value.starts_with('\"') && value.ends_with('\"'))
                        || (value.starts_with('\'') && value.ends_with('\'')))
                {
                    value = &value[1..value.len() - 1];
                }
                if value.is_empty() {
                    token = None;
                } else {
                    validate_token(value)?;
                    token = Some(value.into());
                }
            }
        }
    }
    Ok(token)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::thread;
    use std::time::Instant;

    static NEXT: AtomicU64 = AtomicU64::new(0);
    struct Temp(PathBuf);
    impl Temp {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "story-gateway-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }
    impl Drop for Temp {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    fn story(status: &str) -> Value {
        json!({"id":"ST-001","type":"story","title":"Native tracker","status":status,"size":3,"value":8,
            "sections":{"Story":"As a maintainer\nI push safely.","Acceptance Criteria":"- [ ] Given a story, When pushed, Then it is linked."}})
    }
    fn mock(responses: Vec<(&'static str, u16, Value)>) -> (Gitea, thread::JoinHandle<Vec<Value>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        listener.set_nonblocking(true).unwrap();
        let handle = thread::spawn(move || {
            let mut bodies = Vec::new();
            for (expected, status, response) in responses {
                let deadline = Instant::now() + Duration::from_secs(8);
                let mut socket = loop {
                    match listener.accept() {
                        Ok((socket, _)) => break socket,
                        Err(e)
                            if e.kind() == std::io::ErrorKind::WouldBlock
                                && Instant::now() < deadline =>
                        {
                            thread::sleep(Duration::from_millis(5))
                        }
                        Err(e) => panic!("mock HTTP accept failed: {e}"),
                    }
                };
                socket
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                let mut data = Vec::new();
                let mut buf = [0; 4096];
                let (header_end, length) = loop {
                    let n = socket.read(&mut buf).unwrap();
                    assert!(n > 0);
                    data.extend_from_slice(&buf[..n]);
                    if let Some(index) = data.windows(4).position(|w| w == b"\r\n\r\n") {
                        let headers = String::from_utf8_lossy(&data[..index]);
                        assert_eq!(
                            headers.lines().next().unwrap(),
                            format!("{expected} HTTP/1.1")
                        );
                        assert!(headers
                            .to_lowercase()
                            .contains("authorization: token test-private"));
                        let length = headers
                            .lines()
                            .find_map(|line| {
                                line.to_lowercase()
                                    .strip_prefix("content-length: ")
                                    .and_then(|s| s.parse::<usize>().ok())
                            })
                            .unwrap_or(0);
                        break (index + 4, length);
                    }
                };
                while data.len() < header_end + length {
                    let n = socket.read(&mut buf).unwrap();
                    assert!(n > 0);
                    data.extend_from_slice(&buf[..n]);
                }
                let body = &data[header_end..header_end + length];
                bodies.push(if body.is_empty() {
                    Value::Null
                } else {
                    serde_json::from_slice(body).unwrap()
                });
                let body = response.to_string();
                write!(socket,"HTTP/1.1 {status} Mock\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
            }
            bodies
        });
        (
            Gitea {
                base,
                owner: "acme".into(),
                repo: "shop".into(),
                token: "test-private".into(),
                client: Client::builder()
                    .no_proxy()
                    .redirect(reqwest::redirect::Policy::none())
                    .timeout(Duration::from_secs(3))
                    .build()
                    .unwrap(),
                labels: None,
                merge: GiteaMergeCache {
                    next_page: Some(1),
                    ..GiteaMergeCache::default()
                },
            },
            handle,
        )
    }

    #[test]
    fn validates_identifiers_and_urls_before_io() {
        for id in [
            "",
            "0",
            "-1",
            "1/labels",
            "1?token=x",
            "--help",
            "1.5",
            "18446744073709551616",
        ] {
            assert!(validate_id(id).is_err());
        }
        assert_eq!(validate_id("42").unwrap(), "42");
        for url in [
            "file:///etc/passwd",
            "https://token@example.com",
            "https://example.com?token=x",
            "https://example.com/#x",
        ] {
            assert!(validate_base(url).is_err());
        }
        assert_eq!(
            validate_base("http://127.0.0.1:3000/").unwrap(),
            "http://127.0.0.1:3000"
        );
        assert!(github_created_id("https://github.com/wrong/repo/issues/3", "acme/shop").is_err());
        assert_eq!(
            github_created_id("https://github.com/acme/shop/issues/3\n", "acme/shop").unwrap(),
            "3"
        );
    }

    #[test]
    fn ado_process_states_and_remote_urls() {
        for (process, done, archived) in [
            ("agile", "Closed", "Removed"),
            ("scrum", "Done", "Removed"),
            ("basic", "Done", "Done"),
        ] {
            assert_eq!(ado_state(&story("done"), process), Some(done));
            assert_eq!(ado_state(&story("archived"), process), Some(archived));
            assert_eq!(ado_state(&story("ready"), process), None);
        }
        assert_eq!(
            ado_remote("https://dev.azure.com/acme", "My project/one", "7".into()).url,
            "https://dev.azure.com/acme/My%20project%2Fone/_workitems/edit/7"
        );
    }

    #[test]
    fn gitea_create_paginates_and_reuses_cached_labels() {
        let labels = json!([{"id":1,"name":"story"},{"id":2,"name":"size:3"}]);
        let (gitea, handle) = mock(vec![
            (
                "GET /api/v1/repos/acme/shop/labels?page=1&limit=50",
                200,
                labels,
            ),
            (
                "GET /api/v1/repos/acme/shop/labels?page=2&limit=50",
                200,
                json!([{"id":3,"name":"value:8"}]),
            ),
            (
                "GET /api/v1/repos/acme/shop/labels?page=3&limit=50",
                200,
                json!([]),
            ),
            (
                "POST /api/v1/repos/acme/shop/issues",
                201,
                json!({"number":9}),
            ),
            ("PATCH /api/v1/repos/acme/shop/issues/9", 200, json!({})),
            (
                "POST /api/v1/repos/acme/shop/issues",
                201,
                json!({"number":10}),
            ),
        ]);
        let mut gateway = Gateway {
            config: json!({}),
            backend: Backend::Gitea(gitea),
        };
        assert_eq!(gateway.create(&story("done")).unwrap().remote_id, "9");
        assert_eq!(gateway.create(&story("ready")).unwrap().remote_id, "10");
        let bodies = handle.join().unwrap();
        assert_eq!(bodies[3]["labels"], json!([1, 2, 3]));
        assert_eq!(bodies[4], json!({"state":"closed"}));
        assert_eq!(bodies[3]["title"], "ST-001: Native tracker");
        assert_eq!(bodies[5]["title"], "ST-001: Native tracker");
    }

    #[test]
    fn gitea_update_preserves_team_labels_and_reopens() {
        let (gitea, handle) = mock(vec![
            (
                "GET /api/v1/repos/acme/shop/issues/4",
                200,
                json!({"labels":[{"id":99,"name":"team"},{"id":12,"name":"not-planned"},{"id":13,"name":"size:5"}]}),
            ),
            (
                "GET /api/v1/repos/acme/shop/labels?page=1&limit=50",
                200,
                json!([{"id":1,"name":"story"},{"id":2,"name":"size:3"},{"id":3,"name":"value:8"}]),
            ),
            (
                "GET /api/v1/repos/acme/shop/labels?page=2&limit=50",
                200,
                json!([]),
            ),
            ("PATCH /api/v1/repos/acme/shop/issues/4", 200, json!({})),
            (
                "POST /api/v1/repos/acme/shop/issues/4/labels",
                200,
                json!([]),
            ),
            (
                "DELETE /api/v1/repos/acme/shop/issues/4/labels/12",
                200,
                json!(null),
            ),
            (
                "DELETE /api/v1/repos/acme/shop/issues/4/labels/13",
                200,
                json!(null),
            ),
        ]);
        let mut gateway = Gateway {
            config: json!({}),
            backend: Backend::Gitea(gitea),
        };
        let mut s = story("ready");
        s["remote"] = json!(4);
        gateway.update(&s).unwrap();
        let bodies = handle.join().unwrap();
        assert_eq!(bodies[3]["state"], "open");
        assert_eq!(bodies[3]["title"], "ST-001: Native tracker");
        assert_eq!(bodies[4]["labels"], json!([1, 2, 3]));
        assert_eq!(bodies.len(), 7, "team label 99 is never touched");
    }

    #[test]
    fn gitea_remove_adds_not_planned_without_replacing_labels() {
        let (gitea, handle) = mock(vec![
            (
                "GET /api/v1/repos/acme/shop/labels?page=1&limit=50",
                200,
                json!([]),
            ),
            (
                "POST /api/v1/repos/acme/shop/labels",
                201,
                json!({"name":"not-planned","id":8}),
            ),
            (
                "POST /api/v1/repos/acme/shop/issues/3/labels",
                200,
                json!([]),
            ),
            ("PATCH /api/v1/repos/acme/shop/issues/3", 200, json!({})),
        ]);
        let mut gateway = Gateway {
            config: json!({}),
            backend: Backend::Gitea(gitea),
        };
        gateway.remove("3").unwrap();
        let bodies = handle.join().unwrap();
        assert_eq!(bodies[1], json!({"name":"not-planned","color":"#ededed"}));
        assert_eq!(bodies[2], json!({"labels":[8]}));
        assert_eq!(bodies[3], json!({"state":"closed"}));
    }

    #[test]
    fn gitea_label_creation_handles_concurrent_creator() {
        let (mut gitea, handle) = mock(vec![
            (
                "GET /api/v1/repos/acme/shop/labels?page=1&limit=50",
                200,
                json!([]),
            ),
            (
                "POST /api/v1/repos/acme/shop/labels",
                409,
                json!({"message":"already exists"}),
            ),
            (
                "GET /api/v1/repos/acme/shop/labels?page=1&limit=50",
                200,
                json!([{"id":5,"name":"story"}]),
            ),
            (
                "GET /api/v1/repos/acme/shop/labels?page=2&limit=50",
                200,
                json!([]),
            ),
        ]);
        assert_eq!(gitea.ensure_labels(&["story".into()]).unwrap(), vec![5]);
        assert_eq!(gitea.ensure_labels(&["story".into()]).unwrap(), vec![5]);
        handle.join().unwrap();
    }

    #[test]
    fn gitea_errors_do_not_echo_server_secrets_and_redirects_are_not_followed() {
        for status in [401, 302] {
            let (gitea, handle) = mock(vec![(
                "GET /api/v1/repos/acme/shop/issues/1",
                status,
                json!({"message":"test-private"}),
            )]);
            let error = gitea.api(Method::GET, "/issues/1", None).unwrap_err();
            assert!(error.contains(&format!("HTTP {status}")));
            assert!(!error.contains("test-private"));
            handle.join().unwrap();
        }
    }

    #[cfg(unix)]
    #[test]
    fn secret_files_reject_permissions_symlinks_and_tracked_credentials() {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let tmp = Temp::new();
        fs::create_dir(tmp.0.join(".story-time")).unwrap();
        let path = tmp.0.join(".story-time/.github.env");
        assert_eq!(
            load_secret(&tmp.0, ".github.env", "GH_TOKEN").unwrap(),
            None
        );
        fs::write(&path, "# local\nGH_TOKEN=\"private-token\"\n").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(load_secret(&tmp.0, ".github.env", "GH_TOKEN")
            .unwrap_err()
            .contains("permissions"));
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(
            load_secret(&tmp.0, ".github.env", "GH_TOKEN").unwrap(),
            Some("private-token".into())
        );
        symlink(&path, tmp.0.join(".story-time/.ado.env")).unwrap();
        assert!(load_secret(&tmp.0, ".ado.env", "AZURE_DEVOPS_EXT_PAT")
            .unwrap_err()
            .contains("symlink"));
        assert!(Command::new("git")
            .args(["init", "--quiet"])
            .arg(&tmp.0)
            .status()
            .unwrap()
            .success());
        assert!(Command::new("git")
            .args(["add", "--", ".story-time/.github.env"])
            .current_dir(&tmp.0)
            .status()
            .unwrap()
            .success());
        assert!(load_secret(&tmp.0, ".github.env", "GH_TOKEN")
            .unwrap_err()
            .contains("committed to git"));
    }

    #[test]
    fn constructor_credentials_child() {
        let Some(root) = std::env::var_os("STORY_GATEWAY_CREDENTIAL_TEST_ROOT") else {
            return;
        };
        let tracker = std::env::var("STORY_GATEWAY_CREDENTIAL_TEST_TRACKER").unwrap();
        let config = json!({"tracker":tracker,"github":{"repo":"acme/shop"},
            "ado":{"organization":"https://dev.azure.com/acme","project":"Shop"},
            "gitea":{"baseUrl":"http://127.0.0.1:9","owner":"acme","repo":"shop"}});
        let result = Gateway::new(&config, Path::new(&root));
        let expected = std::env::var("STORY_GATEWAY_CREDENTIAL_TEST_EXPECTED").unwrap();
        if expected == "unsafe" {
            assert!(result.err().unwrap().contains("permissions"));
        } else {
            let gateway = result.unwrap();
            let token = match gateway.backend {
                Backend::Gitea(g) => Some(g.token),
                Backend::Github { cli, .. } | Backend::Ado { cli, .. } => {
                    cli.token.map(|(_, value)| value)
                }
            };
            assert_eq!(
                token.as_deref(),
                if expected == "none" {
                    None
                } else {
                    Some(expected.as_str())
                }
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn constructor_prefers_environment_and_checks_local_secrets() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = Temp::new();
        fs::create_dir(tmp.0.join(".story-time")).unwrap();
        for (tracker, variable) in [
            ("github", "GH_TOKEN"),
            ("ado", "AZURE_DEVOPS_EXT_PAT"),
            ("gitea", "GITEA_TOKEN"),
        ] {
            let run = |environment: Option<&str>, expected: &str| {
                let mut command = Command::new(std::env::current_exe().unwrap());
                command
                    .args([
                        "--exact",
                        "gateway::tests::constructor_credentials_child",
                        "--nocapture",
                    ])
                    .env_remove("GH_TOKEN")
                    .env_remove("GITHUB_TOKEN")
                    .env_remove("AZURE_DEVOPS_EXT_PAT")
                    .env_remove("GITEA_TOKEN")
                    .env("STORY_GATEWAY_CREDENTIAL_TEST_ROOT", &tmp.0)
                    .env("STORY_GATEWAY_CREDENTIAL_TEST_TRACKER", tracker)
                    .env("STORY_GATEWAY_CREDENTIAL_TEST_EXPECTED", expected);
                if let Some(value) = environment {
                    command.env(variable, value);
                }
                let out = command.output().unwrap();
                assert!(
                    out.status.success(),
                    "{}{}",
                    String::from_utf8_lossy(&out.stdout),
                    String::from_utf8_lossy(&out.stderr)
                );
            };
            if tracker != "gitea" {
                run(None, "none");
            }
            let file = tmp.0.join(format!(".story-time/.{tracker}.env"));
            fs::write(&file, format!("{variable}=from-file\n")).unwrap();
            fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
            run(None, "from-file");
            run(Some("from-environment"), "from-environment");
            fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
            run(
                Some("from-environment"),
                if tracker == "gitea" {
                    "from-environment"
                } else {
                    "unsafe"
                },
            );
        }
    }

    fn stub_cli(root: &Path, program: &str) -> Cli {
        let executable = root.join(program);
        let source = r#"
            use std::{env,fs::OpenOptions,io::{Read,Write}};
            fn main() {
                let args:Vec<String>=env::args().skip(1).collect();
                if std::path::Path::new("hang").exists() { loop { std::thread::sleep(std::time::Duration::from_secs(60)); } }
                assert!(!args.iter().any(|s|s.contains("private-cli-token")));
                assert!(env::var("GH_TOKEN").ok().as_deref()==Some("private-cli-token") || env::var("AZURE_DEVOPS_EXT_PAT").ok().as_deref()==Some("private-cli-token"));
                let mut input=String::new(); std::io::stdin().read_to_string(&mut input).unwrap();
                let mut log=OpenOptions::new().create(true).append(true).open("calls").unwrap();
                writeln!(log,"{:?} stdin={}",args,input).unwrap();
                if args.iter().any(|s|s=="fail") { eprintln!("private-cli-token");std::process::exit(7); }
                if args.first().map(String::as_str)==Some("api") {
                    let path=args.get(3).cloned().unwrap_or_default();
                    if path.ends_with("/issue-fields") && args.get(2).map(String::as_str)==Some("GET") {
                        match std::fs::read_to_string("fields.json") { Ok(t)=>print!("{}",t), Err(_)=>{ eprintln!("gh: Not Found (HTTP 404)"); std::process::exit(1);} }
                    } else if path.ends_with("/issue-field-values") && args.get(2).map(String::as_str)==Some("GET") {
                        print!("{}", std::fs::read_to_string("values.json").unwrap_or_else(|_| "[]".into()));
                    } else { print!("{{}}"); }
                    return;
                }
                if args.first().map(String::as_str)==Some("label") && args.get(1).map(String::as_str)==Some("list") {
                    print!("{}", std::fs::read_to_string("labels.json").unwrap_or_else(|_| "[]".into()));
                } else if args.first().map(String::as_str)==Some("issue") {
                    match args[1].as_str() {
                        "create"=>println!("https://github.com/acme/shop/issues/11"),
                        "view"=>println!("{{\"labels\":[{{\"name\":\"team\"}},{{\"name\":\"size:5\"}}],\"state\":\"CLOSED\",\"url\":\"https://github.com/acme/shop/issues/11\"}}"),
                        "list"=>println!("[{{\"number\":11,\"title\":\"ST-001: Native tracker\"}},{{\"number\":13,\"title\":\"ST-0011: Other\"}},{{\"number\":14,\"title\":\"Re: ST-001: x\"}}]"),
                        _=>{}
                    }
                } else if args.iter().any(|s|s=="create") && args.first().map(String::as_str)==Some("boards") { println!("{{\"id\":12}}"); }
                else if args.get(2).map(String::as_str)==Some("show") { println!("{{\"id\":12,\"rev\":3,\"fields\":{{\"System.Tags\":\"story-time; ST-001; team; spike\"}}}}"); }
                else if args.get(1).map(String::as_str)==Some("query") { println!("[{{\"id\":12,\"fields\":{{\"System.Title\":\"ST-001: Native tracker\"}}}},{{\"id\":15,\"fields\":{{\"System.Title\":\"ST-0011: Other\"}}}}]"); }
            }
        "#;
        let mut compiler = Command::new("rustc")
            .args(["--crate-name", "tracker_stub", "-o"])
            .arg(&executable)
            .arg("-")
            .stdin(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        compiler
            .stdin
            .take()
            .unwrap()
            .write_all(source.as_bytes())
            .unwrap();
        let out = compiler.wait_with_output().unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        Cli {
            program: executable,
            root: root.into(),
            token: Some((
                if program == "gh" {
                    "GH_TOKEN"
                } else {
                    "AZURE_DEVOPS_EXT_PAT"
                }
                .into(),
                "private-cli-token".into(),
            )),
            timeout: TRACKER_CLI_TIMEOUT,
        }
    }

    #[test]
    fn tracker_failures_are_classified_without_keeping_their_output() {
        for (stderr, kind) in [
            ("HTTP 503: Service Unavailable", ErrorKind::Retryable),
            ("HTTP 502", ErrorKind::Retryable),
            ("HTTP 429: Too Many Requests", ErrorKind::Retryable),
            (
                "API rate limit exceeded for installation",
                ErrorKind::Retryable,
            ),
            ("HTTP 404: Not Found", ErrorKind::Permanent),
            ("HTTP 410: Gone", ErrorKind::Permanent),
            (
                "GraphQL: Could not resolve to an issue or pull request",
                ErrorKind::Permanent,
            ),
            ("HTTP 401: Bad credentials", ErrorKind::Retryable),
            ("HTTP 403: Resource not accessible", ErrorKind::Retryable),
            ("HTTP 5", ErrorKind::Retryable),
            ("", ErrorKind::Retryable),
        ] {
            assert_eq!(classify(stderr), kind, "{stderr}");
        }
        let tmp = Temp::new();
        let cli = stub_cli(&tmp.0, "gh");
        let error = cli.run_classified(&strings(&["fail"]), None).unwrap_err();
        assert!(!error.message.contains("private-cli-token"), "{error:?}");
    }

    #[test]
    fn a_transferred_issue_is_a_permanent_failure_before_any_edit() {
        let tmp = Temp::new();
        let mut gateway = github_gateway(&tmp);
        if let Backend::Github { repo, .. } = &mut gateway.backend {
            *repo = "acme/other".into();
        }
        let mut s = story("ready");
        s["remote"] = json!(11);
        let error = gateway.update_classified(&s).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Permanent, "{error:?}");
        let calls = fs::read_to_string(tmp.0.join("calls")).unwrap();
        assert!(!calls.contains("\"edit\""), "{calls}");
    }

    fn github_gateway(tmp: &Temp) -> Gateway {
        Gateway {
            config: json!({}),
            backend: Backend::Github {
                repo: "acme/shop".into(),
                cli: stub_cli(&tmp.0, "gh"),
                labels: None,
                fields: None,
            },
        }
    }

    #[test]
    fn existing_github_labels_keep_their_color() {
        let tmp = Temp::new();
        fs::write(
            tmp.0.join("labels.json"),
            r#"[{"name":"size:5"},{"name":"story"}]"#,
        )
        .unwrap();
        let mut s = story("ready");
        s["remote"] = json!(11);
        s["size"] = json!(5);
        github_gateway(&tmp).update(&s).unwrap();
        github_gateway(&tmp).update(&s).unwrap();
        let calls = fs::read_to_string(tmp.0.join("calls")).unwrap();
        assert!(
            !calls.contains("\"label\", \"create\", \"size:5\""),
            "{calls}"
        );
        assert!(!calls.contains("\"--force\""), "{calls}");
        assert_eq!(
            calls
                .lines()
                .filter(|l| l.contains("\"label\", \"list\""))
                .count(),
            2,
            "one list per fresh process: {calls}"
        );
    }

    #[test]
    fn missing_github_labels_are_created_once_with_a_family_color() {
        let tmp = Temp::new();
        let mut s = story("ready");
        s["remote"] = json!(11);
        s["size"] = json!(5);
        let mut gateway = github_gateway(&tmp);
        gateway.update(&s).unwrap();
        gateway.update(&s).unwrap();
        let calls = fs::read_to_string(tmp.0.join("calls")).unwrap();
        let creates = |name: &str, color: &str| {
            calls
                .lines()
                .filter(|l| {
                    l.contains(&format!("\"label\", \"create\", \"{name}\""))
                        && l.contains(&format!("\"--color\", \"{color}\""))
                })
                .count()
        };
        assert_eq!(creates("size:5", "c5def5"), 1, "{calls}");
        assert_eq!(creates("story", "0e8a16"), 1, "{calls}");
        assert_eq!(
            calls
                .lines()
                .filter(|l| l.contains("\"label\", \"list\""))
                .count(),
            1,
            "{calls}"
        );
    }

    #[test]
    fn github_commands_use_stdin_preserve_team_labels_and_sync_state() {
        let tmp = Temp::new();
        let cli = stub_cli(&tmp.0, "gh");
        assert!(!cli
            .run(&strings(&["fail"]), None)
            .unwrap_err()
            .contains("private-cli-token"));
        let mut gateway = Gateway {
            config: json!({}),
            backend: Backend::Github {
                repo: "acme/shop".into(),
                cli,
                labels: None,
                fields: None,
            },
        };
        assert_eq!(
            gateway.find(&story("ready")).unwrap(),
            Some(Remote {
                remote_id: "11".into(),
                url: "https://github.com/acme/shop/issues/11".into()
            })
        );
        assert_eq!(gateway.create(&story("done")).unwrap().remote_id, "11");
        let mut s = story("ready");
        s["remote"] = json!(11);
        gateway.update(&s).unwrap();
        gateway.remove("11").unwrap();
        let calls = fs::read_to_string(tmp.0.join("calls")).unwrap();
        assert!(calls.contains("\"--body-file\", \"-\""));
        assert!(calls.contains("\"list\", \"--repo\", \"acme/shop\", \"--state\", \"open\""));
        assert!(calls.contains("stdin=As a maintainer"));
        assert!(calls.contains("\"--remove-label\", \"size:5\""));
        assert!(!calls.contains("\"--remove-label\", \"team\""));
        assert!(calls.contains("\"reopen\""));
        assert!(calls.contains("\"completed\""));
        assert!(calls.contains("\"not planned\""));
        assert!(!calls.contains("private-cli-token"));
        assert_eq!(
            calls
                .lines()
                .filter(|s| s.contains("\"label\", \"create\", \"story\""))
                .count(),
            1
        );
    }

    #[test]
    fn a_tracker_cli_that_never_exits_is_stopped_with_a_timeout_naming_the_command() {
        let tmp = Temp::new();
        let mut cli = stub_cli(&tmp.0, "gh");
        cli.timeout = Duration::from_secs(1);
        fs::write(tmp.0.join("hang"), "").unwrap();
        let mut gateway = Gateway {
            config: json!({}),
            backend: Backend::Github {
                repo: "acme/shop".into(),
                cli,
                labels: None,
                fields: None,
            },
        };
        let started = std::time::Instant::now();
        let error = gateway.create(&story("ready")).unwrap_err();
        assert!(started.elapsed() < Duration::from_secs(10), "{error}");
        assert!(error.contains("timed out after 1s"), "{error}");
        assert!(error.contains("gh label list"), "{error}");
        assert!(!error.contains("private-cli-token"), "{error}");
    }

    #[test]
    fn ado_commands_use_environment_and_process_state_mapping() {
        let tmp = Temp::new();
        let cli = stub_cli(&tmp.0, "az");
        let config = json!({"ado":{"process":"agile","organization":"https://dev.azure.com/acme","project":"Shop"}});
        let mut gateway = Gateway {
            config,
            backend: Backend::Ado {
                organization: "https://dev.azure.com/acme".into(),
                project: "Shop".into(),
                process: "agile".into(),
                cli,
            },
        };
        assert_eq!(
            gateway.find(&story("ready")).unwrap().unwrap().remote_id,
            "12"
        );
        assert_eq!(gateway.create(&story("done")).unwrap().remote_id, "12");
        let mut s = story("archived");
        s["remote"] = json!(12);
        gateway.update(&s).unwrap();
        gateway.remove("12").unwrap();
        let calls = fs::read_to_string(tmp.0.join("calls")).unwrap();
        assert!(calls.contains("\"--type\", \"User Story\""));
        assert!(
            calls.contains("[System.TeamProject] = 'Shop' AND [System.Title] CONTAINS 'ST-001:'")
        );
        assert!(calls.contains("\"--state\", \"Closed\""));
        assert!(calls.contains("\"--state\", \"Removed\""));
        assert!(calls.contains("\"show\", \"--id\", \"12\""));
        assert!(calls.contains("\"--media-type\", \"application/json-patch+json\""));
        assert!(calls
            .lines()
            .filter(|l| l.contains("\"update\""))
            .all(|l| !l.contains("System.Tags=")));
        assert!(calls.contains("\"delete\", \"--id\", \"12\""));
        assert!(calls.contains("\"--yes\""));
        assert!(!calls.contains("private-cli-token"));
    }

    const FIELDS: &str = r#"[{"id":900,"name":"Epic","data_type":"single_select","options":[{"id":11,"name":"Core cutover","color":"blue","priority":1}]},{"id":901,"name":"Feature","data_type":"text","options":null}]"#;

    fn placed(status: &str) -> Value {
        let mut s = story(status);
        s["remote"] = json!(11);
        s["epic"] = json!("Core cutover");
        s["feature"] = json!("Engine call cutovers");
        s
    }

    #[test]
    fn github_push_mirrors_epic_and_feature_into_org_issue_fields_once_listed() {
        let tmp = Temp::new();
        fs::write(tmp.0.join("fields.json"), FIELDS).unwrap();
        let mut gateway = github_gateway(&tmp);
        gateway.update(&placed("ready")).unwrap();
        gateway.create(&placed("ready")).unwrap();
        let calls = fs::read_to_string(tmp.0.join("calls")).unwrap();
        assert_eq!(
            calls
                .lines()
                .filter(|l| l.contains("\"orgs/acme/issue-fields\""))
                .count(),
            1,
            "the organization's fields are listed once per process: {calls}"
        );
        let posts: Vec<&str> = calls
            .lines()
            .filter(|l| l.contains("\"POST\", \"repos/acme/shop/issues/11/issue-field-values\""))
            .collect();
        assert_eq!(posts.len(), 2, "{calls}");
        assert!(posts[0].ends_with(r#"stdin={"issue_field_values":[{"field_id":900,"value":"Core cutover"},{"field_id":901,"value":"Engine call cutovers"}]}"#), "{calls}");
        assert!(
            calls.contains("\"--add-label\", \"epic:Core cutover\""),
            "{calls}"
        );
        assert!(
            calls.contains("\"--add-label\", \"feature:Engine call cutovers\""),
            "{calls}"
        );
    }

    #[test]
    fn a_missing_epic_option_fails_the_push_naming_sync_fields() {
        let tmp = Temp::new();
        fs::write(tmp.0.join("fields.json"), FIELDS).unwrap();
        let mut s = placed("ready");
        s["epic"] = json!("Recruit portal");
        let error = github_gateway(&tmp).update_classified(&s).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Permanent);
        assert!(
            error.message.contains("story group --sync-fields"),
            "{error:?}"
        );
    }

    #[test]
    fn an_owner_without_issue_fields_gets_labels_only() {
        let tmp = Temp::new();
        github_gateway(&tmp).update(&placed("ready")).unwrap();
        let calls = fs::read_to_string(tmp.0.join("calls")).unwrap();
        assert!(!calls.contains("issue-field-values"), "{calls}");
        assert!(
            calls.contains("\"--add-label\", \"feature:Engine call cutovers\""),
            "{calls}"
        );
    }
}
