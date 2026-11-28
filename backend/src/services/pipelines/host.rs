//! Host side of a running step: services the prelude's `shell`, `checkout` and
//! `require_cred` requests.
//!
//! A handler runs on a blocking thread (the sandbox is synchronous) and drives async work
//! with the runtime handle. Replies are `{"value": …}` or `{"error": "…"}`; the prelude turns
//! an error into a JavaScript exception the script may catch. Returning `Err` from
//! `HostHandler::call` instead aborts the step with an uncatchable trap: used for
//! cancellation and for OffloadMQ being unreachable.

use std::collections::{BTreeMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::Utc;
use serde::Deserialize;
use serde_json::{Value, json};

use crit_shared::data_models::{RepoAuthMethod, RepoLink, RepoProvider};
use crit_shared::pipeline_models::{PipelineRun, ResolvedCommit, RunCall, RunStatus};

use crate::db::ArangoDb;
use crate::pipeline_js::HostHandler;
use crate::services::git::snapshot;
use crate::services::offloadmq::{OffloadClient, TaskId, TaskRequest, TaskStatus, TaskStatusResponse};

use super::PipelineSettings;
use super::checkout::{self, GitAuth};

/// Consecutive failed polls tolerated before the step is aborted.
const MAX_POLL_ERRORS: u32 = 30;
/// Characters of stdout/stderr handed back to the script.
const MAX_CAPTURE_BYTES: usize = 256 * 1024;

/// One run's mutable record plus its cancel flag. Shared by the runner and step handlers.
pub struct RunHandle {
    pub key: String,
    pub doc: Mutex<PipelineRun>,
    pub cancel: AtomicBool,
}

impl RunHandle {
    pub fn new(key: String, doc: PipelineRun) -> Self {
        Self { key, doc: Mutex::new(doc), cancel: AtomicBool::new(false) }
    }

    pub fn canceled(&self) -> bool {
        self.cancel.load(Ordering::SeqCst)
    }

    pub fn update<R>(&self, f: impl FnOnce(&mut PipelineRun) -> R) -> R {
        f(&mut self.doc.lock().expect("run lock poisoned"))
    }

    /// Write the whole run record. Fields the record doesn't model (e.g. `script`) are kept.
    pub async fn persist(&self, db: &ArangoDb) {
        let snapshot = self.update(|doc| doc.clone());
        let Ok(value) = serde_json::to_value(&snapshot) else { return };
        if let Err(e) = db.generic_update("pipeline_runs", &self.key, value).await {
            log::error!("[pipelines] failed to persist run {}: {e}", self.key);
        }
    }
}

/// Project repositories and their credential secrets, loaded when a run starts.
pub struct RepoContext {
    pub repos: Vec<RepoLink>,
    /// `repo_credentials` id → secret.
    pub secrets: BTreeMap<String, String>,
    /// URL of the repository a repo-sourced pipeline was read from.
    pub source_repo: Option<String>,
    /// Branch requested for the run. Applies to the default repository.
    pub run_branch: Option<String>,
}

impl RepoContext {
    pub fn find(&self, wanted: Option<&str>) -> Result<&RepoLink, String> {
        match wanted {
            Some(wanted) => self
                .repos
                .iter()
                .find(|r| r.url == wanted || r.name.as_deref() == Some(wanted))
                .ok_or_else(|| format!("project has no repository {wanted:?}")),
            None => self
                .source_repo
                .as_deref()
                .and_then(|url| self.repos.iter().find(|r| r.url == url))
                .or_else(|| self.repos.first())
                .ok_or_else(|| "project has no repositories to check out".to_string()),
        }
    }

    pub fn secret_for(&self, link: &RepoLink) -> Option<&str> {
        link.credential.as_ref().and_then(|id| self.secrets.get(id)).map(String::as_str)
    }

    fn is_default(&self, link: &RepoLink) -> bool {
        self.find(None).is_ok_and(|d| d.url == link.url)
    }
}

/// Everything a step needs that stays the same for the whole run.
pub struct RunContext {
    pub db: Arc<ArangoDb>,
    pub omq: Arc<OffloadClient>,
    pub rt: tokio::runtime::Handle,
    pub run: Arc<RunHandle>,
    pub repos: RepoContext,
    /// Decrypted project secrets in OffloadMQ credential form.
    pub credentials: Vec<Value>,
    pub credential_names: HashSet<String>,
    pub settings: PipelineSettings,
}

pub struct StepHandler {
    ctx: Arc<RunContext>,
    step: usize,
    auths: Vec<GitAuth>,
}

#[derive(Deserialize)]
struct Request {
    op: String,
    #[serde(default)]
    args: Value,
}

#[derive(Deserialize)]
struct ShellArgs {
    function: String,
    cap: String,
    command: String,
    #[serde(default)]
    pre: String,
    #[serde(default)]
    env: BTreeMap<String, Option<String>>,
    #[serde(default)]
    timeout: Option<u64>,
    /// OffloadMQ agent id to pin the task to (`payload.runner`).
    #[serde(default)]
    runner: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct CheckoutArgs {
    repository: Option<String>,
    branch: Option<String>,
    commit: Option<String>,
    path: Option<String>,
}

enum Reply {
    Value(Value),
    Error(String),
}

impl HostHandler for StepHandler {
    fn call(&mut self, request: &str) -> Result<String, String> {
        let request: Request =
            serde_json::from_str(request).map_err(|_| "malformed host request".to_string())?;
        let reply = match request.op.as_str() {
            "shell" => match serde_json::from_value(request.args) {
                Ok(args) => self.shell(args)?,
                Err(e) => Reply::Error(format!("invalid shell call: {e}")),
            },
            "checkout" => match serde_json::from_value::<CheckoutArgs>(request.args) {
                Ok(args) => self.checkout(args),
                Err(e) => Reply::Error(format!("invalid checkout() options: {e}")),
            },
            "require_cred" => {
                let name = request.args["name"].as_str().unwrap_or_default();
                if self.ctx.credential_names.contains(name) {
                    Reply::Value(Value::Null)
                } else {
                    Reply::Error(format!("required credential {name} is not defined in the project's secrets"))
                }
            }
            other => Reply::Error(format!("unknown host operation {other}")),
        };
        Ok(match reply {
            Reply::Value(value) => json!({ "value": value }),
            Reply::Error(error) => json!({ "error": error }),
        }
        .to_string())
    }
}

impl StepHandler {
    pub fn new(ctx: Arc<RunContext>, step: usize) -> Self {
        Self { ctx, step, auths: Vec::new() }
    }

    fn persist(&self) {
        self.ctx.rt.block_on(self.ctx.run.persist(&self.ctx.db));
    }

    fn update_call(&self, index: usize, f: impl FnOnce(&mut RunCall)) {
        self.ctx.run.update(|doc| {
            if let Some(call) = doc.steps.get_mut(self.step).and_then(|s| s.calls.get_mut(index)) {
                f(call);
            }
        });
    }

    fn log_key(&self, call: usize) -> String {
        let (project, run) = self.ctx.run.update(|d| (d.project.clone(), d.id.clone()));
        format!("{project}:{run}:{}:{call}", self.step)
    }

    fn write_log(&self, call: usize, log: &str, done: bool) {
        let key = self.log_key(call);
        let (project, run) = self.ctx.run.update(|d| (d.project.clone(), d.id.clone()));
        let result = self.ctx.rt.block_on(self.ctx.db.pipeline_log_put(
            &key,
            &project,
            &run,
            self.step,
            call,
            log,
            done,
        ));
        if let Err(e) = result {
            log::warn!("[pipelines] failed to store log {key}: {e}");
        }
    }

    fn shell(&mut self, args: ShellArgs) -> Result<Reply, String> {
        if !matches!(args.cap.as_str(), "shell.any" | "shell.bash") {
            return Ok(Reply::Error(format!("unsupported capability {}", args.cap)));
        }
        if self.ctx.run.canceled() {
            return Err("pipeline run was canceled".into());
        }

        let index = self.ctx.run.update(|doc| {
            let calls = &mut doc.steps[self.step].calls;
            calls.push(RunCall {
                index: calls.len() as u32,
                function: args.function.clone(),
                capability: args.cap.clone(),
                command: args.command.clone(),
                status: RunStatus::Queued,
                omq_cap: None,
                omq_id: None,
                exit_code: None,
                timed_out: false,
                duration_ms: None,
                started_at: Some(Utc::now()),
                finished_at: None,
                error: None,
            });
            calls.len() - 1
        });
        self.persist();

        let task = self.task_request(&args);
        let id = match self.ctx.rt.block_on(self.ctx.omq.submit(&task)) {
            Ok(id) => id,
            Err(e) => {
                let reason = format!("could not submit {}() to OffloadMQ: {e}", args.function);
                self.finish_call(index, RunStatus::Failed, None, Some(reason.clone()));
                return Err(reason);
            }
        };
        self.update_call(index, |call| {
            call.omq_cap = Some(id.cap.clone());
            call.omq_id = Some(id.id.clone());
            call.status = RunStatus::Running;
        });
        self.persist();

        let status = self.wait(index, &id)?;
        Ok(Reply::Value(self.finish(index, status)))
    }

    fn task_request(&self, args: &ShellArgs) -> TaskRequest {
        let (auth_credentials, auth_env) = checkout::auth_payload(&self.auths);
        // Values are literal: `${` would otherwise be an OffloadMQ substitution token.
        let literal = |value: &str| value.replace("${", "$${");
        let mut env = serde_json::Map::new();
        for (name, value) in &auth_env {
            env.insert(name.clone(), json!(literal(value)));
        }
        for (name, value) in &args.env {
            env.insert(name.clone(), value.as_deref().map_or(Value::Null, |v| json!(literal(v))));
        }
        let mut credentials = self.ctx.credentials.clone();
        credentials.extend(auth_credentials);

        let mut payload = json!({
            "command": format!("{}{}", args.pre, args.command),
            "strict": true,
            "workspace": "critical/${rand}",
            "cleanup": "auto",
            "env": env,
            "inherit_env": true,
            "credentials": credentials,
        });
        if let Some(runner) = &args.runner {
            payload["runner"] = json!(runner);
        }

        TaskRequest {
            capability: args.cap.clone(),
            payload,
            runtime_secs: Some(args.timeout.unwrap_or(self.ctx.settings.shell_timeout_secs)),
            max_wait_secs: Some(self.ctx.settings.max_wait_secs),
            ..Default::default()
        }
    }

    /// Poll until the task finishes, streaming its log. `Err` aborts the step.
    fn wait(&self, index: usize, id: &TaskId) -> Result<TaskStatusResponse, String> {
        let mut shown_len = 0;
        let mut errors = 0;
        loop {
            let deadline = Instant::now() + self.ctx.settings.poll_interval;
            while Instant::now() < deadline {
                if self.ctx.run.canceled() {
                    if let Err(e) = self.ctx.rt.block_on(self.ctx.omq.cancel(id)) {
                        log::warn!("[pipelines] cancel of {id} failed: {e}");
                    }
                    self.finish_call(index, RunStatus::Canceled, None, Some("canceled".into()));
                    return Err("pipeline run was canceled".into());
                }
                std::thread::sleep(Duration::from_millis(50).min(self.ctx.settings.poll_interval));
            }
            let status = match self.ctx.rt.block_on(self.ctx.omq.poll(id)) {
                Ok(status) => {
                    errors = 0;
                    status
                }
                Err(e) => {
                    errors += 1;
                    log::warn!("[pipelines] poll of {id} failed ({errors}/{MAX_POLL_ERRORS}): {e}");
                    if errors >= MAX_POLL_ERRORS {
                        let reason = format!("lost contact with OffloadMQ: {e}");
                        self.finish_call(index, RunStatus::Failed, None, Some(reason.clone()));
                        return Err(reason);
                    }
                    continue;
                }
            };
            let log = status.log.as_deref().unwrap_or_default();
            let finished = status.is_finished();
            if log.len() != shown_len || finished {
                self.write_log(index, log, finished);
                shown_len = log.len();
            }
            if finished {
                return Ok(status);
            }
        }
    }

    fn finish_call(&self, index: usize, status: RunStatus, exit_code: Option<i64>, error: Option<String>) {
        self.update_call(index, |call| {
            call.status = status;
            call.exit_code = exit_code;
            call.error = error;
            call.finished_at = Some(Utc::now());
        });
        self.persist();
    }

    /// Record the finished task and build the result the script sees.
    fn finish(&self, index: usize, status: TaskStatusResponse) -> Value {
        let output = status.output.clone().unwrap_or(Value::Null);
        let text = |field: &str| capture(output[field].as_str().unwrap_or_default());
        let timed_out = output["timed_out"].as_bool().unwrap_or(false);
        let mut exit_code = output["exit_code"].as_i64();
        let mut error = None;
        match status.status {
            TaskStatus::Completed => {
                exit_code.get_or_insert(0);
            }
            TaskStatus::Canceled | TaskStatus::CancelRequested => {
                error = Some("the task was canceled in OffloadMQ".to_string());
            }
            _ if exit_code.is_none() => {
                let detail = output["error"]
                    .as_str()
                    .or(output["message"].as_str())
                    .map(str::to_string)
                    .or_else(|| status.log.as_deref().map(|l| tail(l, 500)).filter(|l| !l.is_empty()))
                    .unwrap_or_else(|| format!("task ended as {:?}", status.status));
                error = Some(detail);
            }
            _ => {}
        }
        let ok = exit_code == Some(0) && !timed_out && error.is_none();
        self.update_call(index, |call| {
            call.status = if ok { RunStatus::Succeeded } else { RunStatus::Failed };
            call.exit_code = exit_code;
            call.timed_out = timed_out;
            call.duration_ms = output["duration_ms"].as_u64();
            call.error = error.clone();
            call.finished_at = Some(Utc::now());
        });
        self.persist();
        json!({
            "exitCode": exit_code,
            "stdout": text("stdout"),
            "stderr": text("stderr"),
            "timedOut": timed_out,
            "error": error,
        })
    }

    fn checkout(&mut self, args: CheckoutArgs) -> Reply {
        match self.plan_checkout(args) {
            Ok(value) => Reply::Value(value),
            Err(error) => Reply::Error(format!("checkout() failed: {error}")),
        }
    }

    fn plan_checkout(&mut self, args: CheckoutArgs) -> Result<Value, String> {
        let link = self.ctx.repos.find(args.repository.as_deref())?.clone();
        if matches!(link.provider, RepoProvider::Svn | RepoProvider::Mercurial) {
            return Err("only git repositories are supported".into());
        }
        let secret = self.ctx.repos.secret_for(&link).map(str::to_string);
        let branch = args
            .branch
            .clone()
            .or_else(|| self.ctx.repos.run_branch.clone().filter(|_| self.ctx.repos.is_default(&link)))
            .or_else(|| link.default_branch.clone().filter(|b| !b.is_empty()));

        let commit = match &args.commit {
            Some(sha) => {
                checkout::validate_sha(sha)?;
                ResolvedCommit {
                    repository: link.url.clone(),
                    branch: branch.clone().unwrap_or_default(),
                    sha: sha.to_lowercase(),
                    message: String::new(),
                }
            }
            None => self.resolve(&link, secret.as_deref(), branch.as_deref())?,
        };

        let auth = match link.auth_method {
            RepoAuthMethod::None => None,
            RepoAuthMethod::GithubToken => {
                if !link.url.starts_with("https://") {
                    return Err("github_token auth needs an https:// repository URL".into());
                }
                let token = secret.filter(|s| !s.is_empty()).ok_or("the repository's credential has no token")?;
                Some(GitAuth::Token { url: link.url.clone(), token })
            }
            RepoAuthMethod::Ssh => {
                let key = secret.filter(|s| !s.is_empty()).ok_or("the repository's credential has no SSH key")?;
                Some(GitAuth::SshKey { key })
            }
        };
        let script = checkout::script(&link.url, &commit.branch, &commit.sha, args.path.as_deref().unwrap_or("."))?;
        if let Some(auth) = auth {
            if !self.auths.contains(&auth) {
                self.auths.push(auth);
            }
        }
        Ok(json!({
            "script": script,
            "vars": {
                "GIT_BRANCH": commit.branch,
                "GIT_COMMIT": commit.sha,
                "GIT_COMMIT_MESSAGE": commit.message,
                "REPOSITORY_URL": link.url,
            },
        }))
    }

    /// Resolve a branch once per run; later checkouts of the same branch reuse the commit.
    fn resolve(&self, link: &RepoLink, secret: Option<&str>, branch: Option<&str>) -> Result<ResolvedCommit, String> {
        let key = commit_key(&link.url, branch);
        if let Some(found) = self.ctx.run.update(|d| d.commits.get(&key).cloned()) {
            return Ok(found);
        }
        let snap = self
            .ctx
            .rt
            .block_on(snapshot(link, secret, branch, None))
            .map_err(|e| e.to_string())?;
        let commit = ResolvedCommit {
            repository: link.url.clone(),
            branch: snap.branch,
            sha: snap.sha,
            message: snap.message.trim_end().to_string(),
        };
        self.ctx.run.update(|d| d.commits.insert(key, commit.clone()));
        self.persist();
        Ok(commit)
    }
}

/// Key of a resolved commit in `PipelineRun::commits`.
pub fn commit_key(url: &str, branch: Option<&str>) -> String {
    format!("{url}#{}", branch.unwrap_or("HEAD"))
}

fn capture(text: &str) -> String {
    if text.len() <= MAX_CAPTURE_BYTES {
        return text.to_string();
    }
    let mut start = text.len() - MAX_CAPTURE_BYTES;
    while !text.is_char_boundary(start) {
        start += 1;
    }
    text[start..].to_string()
}

fn tail(text: &str, max: usize) -> String {
    let text = text.trim();
    let mut start = text.len().saturating_sub(max);
    while !text.is_char_boundary(start) {
        start += 1;
    }
    text[start..].to_string()
}
