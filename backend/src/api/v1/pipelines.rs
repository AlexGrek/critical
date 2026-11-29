//! Pipeline actions beyond plain CRUD: discover entries, start a run, cancel it, read logs.
//!
//! Routes use `{kind}` in the position the scoped gitops routes use it, and accept only
//! `pipelines` / `pipeline_runs` there. Access follows the project ACL scoped to
//! `pipelines`, like the CRUD routes; denials return 404.

use std::sync::Arc;

use axum::{
    Json,
    extract::{Path, Query, State},
    http::StatusCode,
};
use serde::Deserialize;
use serde_json::Value;

use crit_shared::pipeline_models::{PipelineActivity, PipelineEntries, PipelineRun, RunLogChunk, RunStatus, RunSummary};
use crit_shared::util_models::Permissions;

use crate::{
    controllers::gitops_controller::parse_acl,
    error::AppError,
    middleware::auth::AuthenticatedUser,
    state::AppState,
};

use super::scoped_gitops::{resolve_auth, validate_project};

/// Largest log slice returned per request.
const MAX_LOG_CHUNK: usize = 256 * 1024;

/// Newest runs read for `pipeline_activity` estimates and history.
const ACTIVITY_WINDOW: u32 = 200;
const ACTIVITY_DEFAULT_LIMIT: usize = 25;
const ACTIVITY_MAX_LIMIT: usize = 100;

#[derive(Deserialize)]
pub struct ActivityQuery {
    pub pipeline: Option<String>,
    pub limit: Option<usize>,
}

#[derive(Deserialize)]
pub struct EntriesQuery {
    pub branch: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StartRunRequest {
    pub entry: String,
    #[serde(default)]
    pub branch: Option<String>,
}

#[derive(Deserialize)]
pub struct LogQuery {
    #[serde(default)]
    pub offset: usize,
}

/// Load a scoped document after checking `required` on the project's `pipelines` scope.
async fn authorize(
    state: &AppState,
    user_id: &str,
    project_id: &str,
    kind: &str,
    id: &str,
    required: Permissions,
) -> Result<(Value, Value), AppError> {
    let not_found = || AppError::not_found(format!("{kind}/{id}"));
    let project = validate_project(state, project_id).await?;
    let ctrl = state.controller.for_kind(kind);
    let doc = state
        .db
        .generic_get_scoped(kind, project_id, &ctrl.scoped_db_key(project_id, id))
        .await?
        .ok_or_else(not_found)?;
    let (principals, super_bypass) = resolve_auth(state, user_id, ctrl.super_permission()).await?;
    if !super_bypass {
        let project_acl = parse_acl(&project).ok();
        if !ctrl.check_hybrid_acl(&doc, &principals, required, project_acl.as_ref()) {
            log::debug!("[ACL] pipelines: {required:?} denied for user={user_id} on {kind}/{id} in {project_id}");
            return Err(not_found());
        }
    }
    Ok((project, doc))
}

fn expect_kind(kind: &str, wanted: &str) -> Result<(), AppError> {
    if kind == wanted {
        Ok(())
    } else {
        Err(AppError::not_found(format!("no such route for {kind}")))
    }
}

/// GET /v1/projects/{project}/pipelines/{id}/entries?branch=
pub async fn list_entries(
    AuthenticatedUser(user_id): AuthenticatedUser,
    Path((project_id, kind, id)): Path<(String, String, String)>,
    Query(query): Query<EntriesQuery>,
    State(state): State<Arc<AppState>>,
) -> Result<Json<PipelineEntries>, AppError> {
    expect_kind(&kind, "pipelines")?;
    let (project, pipeline) = authorize(&state, &user_id, &project_id, &kind, &id, Permissions::READ).await?;
    let resolved = state
        .pipelines
        .resolve_source(&project, &pipeline, query.branch.as_deref())
        .await?;
    Ok(Json(PipelineEntries {
        commit: resolved.commit,
        steps: resolved.discovered.steps,
        pipelines: resolved.discovered.pipelines,
    }))
}

/// POST /v1/projects/{project}/pipelines/{id}/runs  `{ "entry": "SHIP", "branch": "main" }`
pub async fn start_run(
    AuthenticatedUser(user_id): AuthenticatedUser,
    Path((project_id, kind, id)): Path<(String, String, String)>,
    State(state): State<Arc<AppState>>,
    Json(body): Json<StartRunRequest>,
) -> Result<(StatusCode, Json<PipelineRun>), AppError> {
    expect_kind(&kind, "pipelines")?;
    let (project, pipeline) = authorize(&state, &user_id, &project_id, &kind, &id, Permissions::CREATE).await?;
    if body.entry.trim().is_empty() {
        return Err(AppError::bad_request("entry is required"));
    }
    let run = state
        .pipelines
        .start_run(&project, &pipeline, &body.entry, body.branch, &user_id)
        .await?;
    Ok((StatusCode::ACCEPTED, Json(run)))
}

/// POST /v1/projects/{project}/pipeline_runs/{id}/cancel
pub async fn cancel_run(
    AuthenticatedUser(user_id): AuthenticatedUser,
    Path((project_id, kind, id)): Path<(String, String, String)>,
    State(state): State<Arc<AppState>>,
) -> Result<(StatusCode, Json<PipelineRun>), AppError> {
    expect_kind(&kind, "pipeline_runs")?;
    let (_, doc) = authorize(&state, &user_id, &project_id, &kind, &id, Permissions::MODIFY).await?;
    let run: PipelineRun =
        serde_json::from_value(doc.clone()).map_err(|e| AppError::Internal(anyhow::anyhow!("unreadable run {id}: {e}")))?;
    if run.status.is_terminal() {
        return Err(AppError::conflict(format!("run {id} already finished ({})", run.status.as_str())));
    }
    let key = format!("{project_id}:{id}");
    let run = if state.pipelines.cancel(&key) {
        run
    } else {
        // Nothing in this process is executing it (e.g. left over from a crash).
        state.pipelines.abandon(run, RunStatus::Canceled, "canceled").await
    };
    state
        .events
        .entity_lifecycle(
            crit_shared::event_models::EventPriority::Note,
            &user_id,
            &format!("pipeline_runs/{key}"),
            "cancel_requested",
            None,
        )
        .await;
    Ok((StatusCode::ACCEPTED, Json(run)))
}

/// GET /v1/projects/{project}/pipeline_runs/{id}/logs/{step}/{call}?offset=N
pub async fn get_log(
    AuthenticatedUser(user_id): AuthenticatedUser,
    Path((project_id, kind, id, step, call)): Path<(String, String, String, usize, usize)>,
    Query(query): Query<LogQuery>,
    State(state): State<Arc<AppState>>,
) -> Result<Json<RunLogChunk>, AppError> {
    expect_kind(&kind, "pipeline_runs")?;
    let (_, run) = authorize(&state, &user_id, &project_id, &kind, &id, Permissions::READ).await?;
    let call_doc = run
        .pointer(&format!("/steps/{step}/calls/{call}"))
        .ok_or_else(|| AppError::not_found(format!("pipeline_runs/{id} step {step} call {call}")))?;
    let call_finished = call_doc["status"]
        .as_str()
        .is_some_and(|s| !matches!(s, "queued" | "running"));

    let key = format!("{project_id}:{id}:{step}:{call}");
    let stored = state.db.generic_get("pipeline_logs", &key).await?;
    let log = stored.as_ref().and_then(|d| d["log"].as_str()).unwrap_or_default();
    let done = call_finished || stored.as_ref().is_some_and(|d| d["done"] == true);

    let mut start = query.offset.min(log.len());
    while !log.is_char_boundary(start) {
        start -= 1;
    }
    let mut end = (start + MAX_LOG_CHUNK).min(log.len());
    while !log.is_char_boundary(end) {
        end -= 1;
    }
    Ok(Json(RunLogChunk {
        log: log[start..end].to_string(),
        next_offset: end,
        done: done && end == log.len(),
    }))
}

fn summaries(docs: Vec<Value>) -> Result<Vec<RunSummary>, AppError> {
    docs.into_iter()
        .map(|doc| {
            serde_json::from_value(doc).map_err(|e| AppError::Internal(anyhow::anyhow!("unreadable pipeline run: {e}")))
        })
        .collect()
}

/// GET /v1/projects/{project}/pipeline_activity?pipeline=&limit=
pub async fn activity(
    AuthenticatedUser(user_id): AuthenticatedUser,
    Path(project_id): Path<String>,
    Query(query): Query<ActivityQuery>,
    State(state): State<Arc<AppState>>,
) -> Result<Json<PipelineActivity>, AppError> {
    let project = validate_project(&state, &project_id).await?;
    let ctrl = state.controller.for_kind("pipeline_runs");
    let (principals, super_bypass) = resolve_auth(&state, &user_id, ctrl.super_permission()).await?;
    // Runs have no ACL of their own, so an empty document checks the project ACL.
    if !super_bypass
        && !ctrl.check_hybrid_acl(&Value::Null, &principals, Permissions::READ, parse_acl(&project).ok().as_ref())
    {
        return Err(AppError::not_found(format!("projects/{project_id}")));
    }
    let pipeline = query.pipeline.as_deref().filter(|p| !p.is_empty());
    let limit = query.limit.unwrap_or(ACTIVITY_DEFAULT_LIMIT).min(ACTIVITY_MAX_LIMIT);
    let (window, active) = tokio::try_join!(
        state.db.pipeline_run_window(&project_id, pipeline, ACTIVITY_WINDOW),
        state.db.active_pipeline_runs(&project_id, pipeline),
    )?;
    Ok(Json(PipelineActivity::build(summaries(window)?, summaries(active)?, limit)))
}
