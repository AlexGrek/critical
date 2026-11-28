//! `pipeline_runs`: run records. Readable through the scoped gitops API; created only by
//! `POST /v1/projects/{project}/pipelines/{id}/runs` and updated only by the engine.

use async_trait::async_trait;
use serde_json::Value;

use crate::{error::AppError, middleware::auth::Auth};

use super::gitops_controller::{KindController, filter_to_brief};
use super::pipeline_controller::{PIPELINES_SCOPE, scoped_external};

const LIST_FIELDS: &[&str] = &[
    "_key", "id", "project", "pipeline", "entry", "status", "branch", "triggered_by",
    "created_at", "started_at", "finished_at", "error",
];

pub struct PipelineRunController;

#[async_trait]
impl KindController for PipelineRunController {
    async fn can_read(&self, _: &str, _: Option<&Value>) -> Result<bool, AppError> {
        Ok(false)
    }

    async fn can_write(&self, _: &str, _: Option<&Value>) -> Result<bool, AppError> {
        Ok(false)
    }

    fn is_scoped(&self) -> bool {
        true
    }

    fn project_acl_scope(&self) -> Option<&'static str> {
        Some(PIPELINES_SCOPE)
    }

    fn scoped_db_key(&self, project: &str, id: &str) -> String {
        format!("{project}:{id}")
    }

    fn to_internal(&self, _: Value, _: &Auth) -> Result<Value, AppError> {
        Err(AppError::bad_request(
            "pipeline runs are created with POST /v1/projects/{project}/pipelines/{id}/runs and cannot be written directly",
        ))
    }

    fn to_external(&self, doc: Value) -> Value {
        scoped_external(doc)
    }

    fn to_list_external(&self, doc: Value) -> Value {
        filter_to_brief(
            scoped_external(doc),
            &["id", "project", "pipeline", "entry", "status", "branch", "triggered_by", "created_at", "started_at", "finished_at", "error"],
        )
    }

    fn list_projection_fields(&self) -> Option<&'static [&'static str]> {
        Some(LIST_FIELDS)
    }
}
