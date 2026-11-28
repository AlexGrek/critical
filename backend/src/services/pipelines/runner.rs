//! Pipeline runs: resolve the source, create the run record, execute steps in order.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, Mutex};

use chrono::Utc;
use ring::aead::LessSafeKey;
use serde_json::{Value, json};
use tokio::sync::Semaphore;

use crit_shared::data_models::RepoLink;
use crit_shared::event_models::EventPriority;
use crit_shared::pipeline_models::{
    PipelineRun, PipelineSource, ResolvedCommit, RunSource, RunStatus, RunStep,
};

use crate::controllers::project_secret_controller;
use crate::db::ArangoDb;
use crate::error::AppError;
use crate::events::EventLogger;
use crate::pipeline_js::{JavaScriptError, shared_sandbox};
use crate::services::git::snapshot;
use crate::services::offloadmq::{OffloadClient, TaskId};

use super::PipelineSettings;
use super::discover::{Discovered, discover};
use super::host::{RepoContext, RunContext, RunHandle, StepHandler, commit_key};
use super::step_source;

/// A pipeline's script, where it came from, and what it defines.
pub struct ResolvedSource {
    pub script: String,
    pub source: RunSource,
    pub commit: Option<ResolvedCommit>,
    /// Keys under which `commit` is pre-seeded in the run's commit cache, so a
    /// `checkout()` of the same branch builds exactly the script's commit.
    pub commit_keys: Vec<String>,
    pub discovered: Discovered,
}

pub struct PipelineEngine {
    db: Arc<ArangoDb>,
    omq: Option<Arc<OffloadClient>>,
    secrets_key: Option<Arc<LessSafeKey>>,
    events: Arc<EventLogger>,
    settings: PipelineSettings,
    active: Mutex<HashMap<String, Arc<RunHandle>>>,
    permits: Arc<Semaphore>,
}

impl PipelineEngine {
    pub fn new(
        db: Arc<ArangoDb>,
        omq: Option<Arc<OffloadClient>>,
        secrets_key: Option<Arc<LessSafeKey>>,
        events: Arc<EventLogger>,
        settings: PipelineSettings,
    ) -> Self {
        let permits = Arc::new(Semaphore::new(settings.max_concurrent_runs.max(1)));
        Self { db, omq, secrets_key, events, settings, active: Mutex::new(HashMap::new()), permits }
    }

    /// Read a pipeline's script (fetching it from its repository if needed) and discover
    /// its steps and pipelines. `branch` is the run's requested branch.
    pub async fn resolve_source(
        &self,
        project: &Value,
        pipeline: &Value,
        branch: Option<&str>,
    ) -> Result<ResolvedSource, AppError> {
        let source: PipelineSource = serde_json::from_value(pipeline["source"].clone())
            .map_err(|e| AppError::bad_request(format!("pipeline has an invalid source: {e}")))?;
        let (script, mut run_source, commit, commit_keys) = match source {
            PipelineSource::Inline { script } => {
                let run_source = RunSource {
                    kind: "inline".into(),
                    repository: None,
                    path: None,
                    branch: None,
                    commit: None,
                    script_sha256: String::new(),
                };
                (script, run_source, None, Vec::new())
            }
            PipelineSource::Repo { repository, path, branch: source_branch } => {
                let repos = self.repo_context(project, None, branch).await?;
                let link = repos.find(repository.as_deref()).map_err(AppError::bad_request)?.clone();
                let wanted = source_branch.as_deref().or(branch);
                let snap = snapshot(&link, repos.secret_for(&link), wanted, Some(&path)).await?;
                let commit = ResolvedCommit {
                    repository: link.url.clone(),
                    branch: snap.branch.clone(),
                    sha: snap.sha.clone(),
                    message: snap.message.trim_end().to_string(),
                };
                let run_source = RunSource {
                    kind: "repo".into(),
                    repository: Some(link.url.clone()),
                    path: Some(path),
                    branch: Some(snap.branch),
                    commit: Some(snap.sha),
                    script_sha256: String::new(),
                };
                let mut keys = vec![commit_key(&link.url, Some(&commit.branch))];
                if wanted.is_none() {
                    // A checkout() with no branch anywhere looks the remote HEAD up.
                    keys.push(commit_key(&link.url, None));
                }
                (snap.file.unwrap_or_default(), run_source, Some(commit), keys)
            }
        };
        run_source.script_sha256 = sha256_hex(script.as_bytes());
        let discovered = discover(shared_sandbox(), &script).map_err(AppError::bad_request)?;
        Ok(ResolvedSource { script, source: run_source, commit, commit_keys, discovered })
    }

    /// Create a run for `entry` (a pipeline name, or a single step) and start it.
    pub async fn start_run(
        self: &Arc<Self>,
        project: &Value,
        pipeline: &Value,
        entry: &str,
        branch: Option<String>,
        user: &str,
    ) -> Result<PipelineRun, AppError> {
        let omq = self.omq.clone().ok_or_else(|| {
            AppError::SchedulingImpossible("OffloadMQ is not configured (set OFFLOADMQ_URL and OFFLOADMQ_API_KEY)".into())
        })?;
        if let Some(b) = branch.as_deref() {
            if b.is_empty() || b.starts_with('-') || b.contains("..") || b.chars().any(|c| c.is_whitespace() || c.is_control()) {
                return Err(AppError::bad_request(format!("invalid branch name {b:?}")));
            }
        }
        let project_id = project["_key"].as_str().unwrap_or_default().to_string();
        let pipeline_id = pipeline["id"].as_str().unwrap_or_default().to_string();
        let resolved = self.resolve_source(project, pipeline, branch.as_deref()).await?;
        let steps = resolved.discovered.entry_steps(entry).ok_or_else(|| {
            AppError::bad_request(format!(
                "{entry} is not a pipeline or step in this script (pipelines: {}; steps: {})",
                join(resolved.discovered.pipelines.keys()),
                join(resolved.discovered.steps.iter())
            ))
        })?;

        let run_id = ulid::Ulid::new().to_string().to_lowercase();
        let key = format!("{project_id}:{run_id}");
        let mut commits = BTreeMap::new();
        if let Some(commit) = &resolved.commit {
            for key in &resolved.commit_keys {
                commits.insert(key.clone(), commit.clone());
            }
        }
        let run = PipelineRun {
            id: run_id.clone(),
            project: project_id.clone(),
            pipeline: pipeline_id.clone(),
            entry: entry.to_string(),
            status: RunStatus::Queued,
            branch: branch.clone(),
            triggered_by: user.to_string(),
            created_at: Utc::now(),
            started_at: None,
            finished_at: None,
            error: None,
            source: Some(resolved.source.clone()),
            commits,
            steps: steps
                .iter()
                .map(|name| RunStep {
                    name: name.clone(),
                    status: RunStatus::Queued,
                    started_at: None,
                    finished_at: None,
                    error: None,
                    calls: Vec::new(),
                })
                .collect(),
        };
        let mut doc = serde_json::to_value(&run).map_err(|e| AppError::Internal(e.into()))?;
        doc["_key"] = json!(key);
        doc["script"] = json!(resolved.script);
        self.db.ensure_collection("pipeline_runs").await?;
        self.db.generic_create("pipeline_runs", doc).await?;

        let repos = self
            .repo_context(project, resolved.source.repository.clone(), branch.as_deref())
            .await?;
        let handle = Arc::new(RunHandle::new(key.clone(), run.clone()));
        self.active.lock().expect("active runs lock").insert(key.clone(), handle.clone());

        let engine = self.clone();
        let script = resolved.script;
        tokio::spawn(async move { engine.execute(handle, omq, repos, script).await });

        self.events
            .entity_lifecycle(
                EventPriority::Note,
                user,
                &format!("pipeline_runs/{key}"),
                "started",
                Some(json!({ "project": project_id, "pipeline": pipeline_id, "entry": entry })),
            )
            .await;
        Ok(run)
    }

    /// Ask a run to stop. Returns `false` if this process isn't executing it.
    pub fn cancel(&self, key: &str) -> bool {
        match self.active.lock().expect("active runs lock").get(key) {
            Some(handle) => {
                handle.cancel.store(true, std::sync::atomic::Ordering::SeqCst);
                true
            }
            None => false,
        }
    }

    /// Mark a run that no process is executing as finished with `status`.
    pub async fn abandon(&self, mut run: PipelineRun, status: RunStatus, reason: &str) -> PipelineRun {
        if let Some(omq) = &self.omq {
            for id in in_flight_tasks(&run) {
                if let Err(e) = omq.cancel(&id).await {
                    log::warn!("[pipelines] cancel of {id} failed: {e}");
                }
            }
        }
        let now = Utc::now();
        for step in &mut run.steps {
            for call in &mut step.calls {
                if !call.status.is_terminal() {
                    call.status = status;
                    call.error.get_or_insert_with(|| reason.to_string());
                    call.finished_at = Some(now);
                }
            }
            match step.status {
                RunStatus::Running => {
                    step.status = status;
                    step.error.get_or_insert_with(|| reason.to_string());
                    step.finished_at = Some(now);
                }
                RunStatus::Queued => step.status = RunStatus::Skipped,
                _ => {}
            }
        }
        run.status = status;
        run.error.get_or_insert_with(|| reason.to_string());
        run.finished_at = Some(now);
        let key = format!("{}:{}", run.project, run.id);
        match serde_json::to_value(&run) {
            Ok(value) => {
                if let Err(e) = self.db.generic_update("pipeline_runs", &key, value).await {
                    log::error!("[pipelines] failed to update abandoned run {key}: {e}");
                }
            }
            Err(e) => log::error!("[pipelines] failed to serialize run {key}: {e}"),
        }
        run
    }

    /// Runs left queued or running by a previous process can't continue: fail them and
    /// cancel their OffloadMQ tasks. Assumes one backend replica executes pipelines.
    pub async fn recover(&self) {
        let runs = match self.db.unfinished_pipeline_runs().await {
            Ok(runs) => runs,
            Err(e) => {
                log::error!("[pipelines] could not list unfinished runs: {e}");
                return;
            }
        };
        let count = runs.len();
        for doc in runs {
            match serde_json::from_value::<PipelineRun>(doc) {
                Ok(run) => {
                    self.abandon(run, RunStatus::Failed, "interrupted by a server restart").await;
                }
                Err(e) => log::error!("[pipelines] skipping unreadable run during recovery: {e}"),
            }
        }
        if count > 0 {
            log::warn!("[pipelines] marked {count} interrupted run(s) as failed");
            self.events
                .background_event(
                    EventPriority::Important,
                    vec!["pipeline_runs".into()],
                    Some(json!({ "action": "recovered_interrupted_runs", "count": count })),
                )
                .await;
        }
    }

    async fn repo_context(
        &self,
        project: &Value,
        source_repo: Option<String>,
        run_branch: Option<&str>,
    ) -> Result<RepoContext, AppError> {
        let repos: Vec<RepoLink> = serde_json::from_value(project["repositories"].clone()).unwrap_or_default();
        let mut secrets = BTreeMap::new();
        for id in repos.iter().filter_map(|r| r.credential.as_ref()) {
            if secrets.contains_key(id) {
                continue;
            }
            if let Some(doc) = self.db.generic_get("repo_credentials", id).await? {
                if let Some(secret) = doc["secret"].as_str() {
                    secrets.insert(id.clone(), secret.to_string());
                }
            }
        }
        Ok(RepoContext { repos, secrets, source_repo, run_branch: run_branch.map(str::to_string) })
    }

    /// Decrypt every project secret into OffloadMQ credential form.
    async fn project_credentials(&self, project: &str) -> Result<(Vec<Value>, HashSet<String>), String> {
        let docs = self
            .db
            .project_secret_docs(project)
            .await
            .map_err(|e| format!("could not load project secrets: {e}"))?;
        if docs.is_empty() {
            return Ok((Vec::new(), HashSet::new()));
        }
        let key = self
            .secrets_key
            .as_deref()
            .ok_or("PROJECT_SECRETS_KEY is not configured, so project secrets cannot be decrypted")?;
        let mut credentials = Vec::new();
        let mut names = HashSet::new();
        for doc in docs {
            let doc_key = doc["_key"].as_str().unwrap_or_default();
            let envelope = doc["credential_v1"].as_str().unwrap_or_default();
            let credential = project_secret_controller::open(key, doc_key, envelope).map_err(|e| e.to_string())?;
            names.insert(credential.name.clone());
            credentials.push(serde_json::to_value(&credential).map_err(|e| e.to_string())?);
        }
        Ok((credentials, names))
    }

    async fn execute(
        self: Arc<Self>,
        run: Arc<RunHandle>,
        omq: Arc<OffloadClient>,
        repos: RepoContext,
        script: String,
    ) {
        let _permit = self.permits.clone().acquire_owned().await.expect("semaphore never closes");
        let project = run.update(|d| d.project.clone());

        let outcome = if run.canceled() {
            Err((RunStatus::Canceled, "canceled before it started".to_string()))
        } else {
            run.update(|d| {
                d.status = RunStatus::Running;
                d.started_at = Some(Utc::now());
            });
            run.persist(&self.db).await;
            match self.project_credentials(&project).await {
                Ok((credentials, credential_names)) => {
                    let ctx = Arc::new(RunContext {
                        db: self.db.clone(),
                        omq,
                        rt: tokio::runtime::Handle::current(),
                        run: run.clone(),
                        repos,
                        credentials,
                        credential_names,
                        settings: self.settings.clone(),
                    });
                    self.run_steps(&ctx, &script).await
                }
                Err(reason) => Err((RunStatus::Failed, reason)),
            }
        };

        let now = Utc::now();
        run.update(|d| {
            for step in d.steps.iter_mut().filter(|s| s.status == RunStatus::Queued) {
                step.status = RunStatus::Skipped;
            }
            d.finished_at = Some(now);
            match &outcome {
                Ok(()) => d.status = RunStatus::Succeeded,
                Err((status, reason)) => {
                    d.status = *status;
                    d.error = Some(reason.clone());
                }
            }
        });
        run.persist(&self.db).await;
        self.active.lock().expect("active runs lock").remove(&run.key);

        let (status, triggered_by) = run.update(|d| (d.status, d.triggered_by.clone()));
        let priority = if status == RunStatus::Failed { EventPriority::Important } else { EventPriority::Note };
        self.events
            .entity_lifecycle(
                priority,
                &triggered_by,
                &format!("pipeline_runs/{}", run.key),
                status.as_str(),
                Some(json!({ "project": project, "status": status })),
            )
            .await;
        log::info!("[pipelines] run {} finished: {}", run.key, status.as_str());
    }

    async fn run_steps(&self, ctx: &Arc<RunContext>, script: &str) -> Result<(), (RunStatus, String)> {
        let names: Vec<String> = ctx.run.update(|d| d.steps.iter().map(|s| s.name.clone()).collect());
        for (index, name) in names.iter().enumerate() {
            if ctx.run.canceled() {
                return Err((RunStatus::Canceled, "canceled".into()));
            }
            ctx.run.update(|d| {
                d.steps[index].status = RunStatus::Running;
                d.steps[index].started_at = Some(Utc::now());
            });
            ctx.run.persist(&self.db).await;

            let handler = StepHandler::new(ctx.clone(), index);
            let source = step_source(script, name);
            let fuel = self.settings.step_fuel;
            let result = tokio::task::spawn_blocking(move || {
                shared_sandbox().eval_step(&source, Box::new(handler), fuel)
            })
            .await;
            let outcome = match result {
                Ok(Ok(_)) => Ok(()),
                Ok(Err(_)) if ctx.run.canceled() => Err((RunStatus::Canceled, "canceled".to_string())),
                Ok(Err(JavaScriptError::Execution(message))) => {
                    Err((RunStatus::Failed, super::script_error(script, &message)))
                }
                Ok(Err(e)) => Err((RunStatus::Failed, e.to_string())),
                Err(e) => Err((RunStatus::Failed, format!("step crashed: {e}"))),
            };
            ctx.run.update(|d| {
                let step = &mut d.steps[index];
                step.finished_at = Some(Utc::now());
                match &outcome {
                    Ok(()) => step.status = RunStatus::Succeeded,
                    Err((status, reason)) => {
                        step.status = *status;
                        step.error = Some(reason.clone());
                    }
                }
            });
            ctx.run.persist(&self.db).await;
            if let Err((status, reason)) = outcome {
                return Err((status, format!("step {name}: {reason}")));
            }
        }
        Ok(())
    }
}

fn in_flight_tasks(run: &PipelineRun) -> Vec<TaskId> {
    run.steps
        .iter()
        .flat_map(|s| &s.calls)
        .filter(|c| !c.status.is_terminal())
        .filter_map(|c| Some(TaskId { cap: c.omq_cap.clone()?, id: c.omq_id.clone()? }))
        .collect()
}

fn sha256_hex(data: &[u8]) -> String {
    ring::digest::digest(&ring::digest::SHA256, data)
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn join<'a>(names: impl Iterator<Item = &'a String>) -> String {
    let joined = names.map(String::as_str).collect::<Vec<_>>().join(", ");
    if joined.is_empty() { "none".into() } else { joined }
}
