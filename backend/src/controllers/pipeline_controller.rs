//! `pipelines`: project-scoped pipeline definitions (JavaScript source, inline or in a repo).

use async_trait::async_trait;
use serde_json::{Value, json};

use crit_shared::pipeline_models::PipelineSource;

use crate::{error::AppError, middleware::auth::Auth, pipeline_js::shared_sandbox};

use super::gitops_controller::{KindController, filter_to_brief, inject_create_defaults};

/// ACL scope on project entries that governs pipelines and their runs.
pub const PIPELINES_SCOPE: &str = "pipelines";
const MAX_SCRIPT_BYTES: usize = 128 * 1024;

const LIST_FIELDS: &[&str] = &["_key", "id", "project", "name", "description", "labels", "source"];

pub struct PipelineController;

/// Validate an ID used as the project-local part of a composite key.
pub fn validate_local_id(id: &str, what: &str) -> Result<(), AppError> {
    if id.is_empty()
        || id.len() > 96
        || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return Err(AppError::bad_request(format!(
            "{what} ID must be 1–96 letters, digits, underscores or hyphens"
        )));
    }
    Ok(())
}

/// Strip ArangoDB fields; the composite `_key` must not overwrite the local `id`.
pub fn scoped_external(mut doc: Value) -> Value {
    if let Some(obj) = doc.as_object_mut() {
        for field in ["_key", "_id", "_rev"] {
            obj.remove(field);
        }
        obj.entry("labels").or_insert_with(|| json!({}));
    }
    doc
}

#[async_trait]
impl KindController for PipelineController {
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

    fn prepare_create(&self, body: &mut Value, user: &str) {
        if let Some(obj) = body.as_object_mut() {
            obj.remove("state");
        }
        inject_create_defaults(body, user);
    }

    fn to_internal(&self, body: Value, _: &Auth) -> Result<Value, AppError> {
        let id = body.get("id").and_then(Value::as_str).unwrap_or_default();
        validate_local_id(id, "pipeline")?;
        let project = body
            .get("project")
            .and_then(Value::as_str)
            .ok_or_else(|| AppError::bad_request("project is required"))?;
        let doc_key = self.scoped_db_key(project, id);
        if doc_key.len() > 254 {
            return Err(AppError::bad_request("combined project and pipeline ID is too long"));
        }

        let source: PipelineSource = serde_json::from_value(
            body.get("source").cloned().ok_or_else(|| AppError::bad_request("source is required"))?,
        )
        .map_err(|e| AppError::bad_request(format!("invalid source: {e}")))?;
        match &source {
            PipelineSource::Inline { script } => {
                if script.len() > MAX_SCRIPT_BYTES {
                    return Err(AppError::bad_request(format!(
                        "inline script exceeds {MAX_SCRIPT_BYTES} bytes"
                    )));
                }
                // Reject scripts that would fail at run time anyway.
                crate::services::pipelines::discover::discover(shared_sandbox(), script)
                    .map_err(|e| AppError::bad_request(format!("invalid pipeline script: {e}")))?;
            }
            PipelineSource::Repo { path, .. } => {
                if path.is_empty() || path.starts_with('/') || path.split('/').any(|p| p == "..") {
                    return Err(AppError::bad_request("source.path must be a relative path in the repository"));
                }
            }
        }

        let name = body
            .get("name")
            .and_then(Value::as_str)
            .filter(|n| !n.trim().is_empty())
            .unwrap_or(id);
        let mut doc = json!({
            "_key": doc_key,
            "id": id,
            "project": project,
            "name": name,
            "source": source,
            "labels": body.get("labels").cloned().unwrap_or_else(|| json!({})),
            "annotations": body.get("annotations").cloned().unwrap_or_else(|| json!({})),
        });
        if let Some(description) = body.get("description").and_then(Value::as_str) {
            doc["description"] = json!(description);
        }
        if let Some(state) = body.get("state") {
            doc["state"] = state.clone();
        }
        Ok(doc)
    }

    fn to_external(&self, doc: Value) -> Value {
        scoped_external(doc)
    }

    fn to_list_external(&self, doc: Value) -> Value {
        let mut doc = filter_to_brief(scoped_external(doc), &["id", "project", "name", "description", "labels", "source"]);
        // Lists show where the source lives, not the whole inline script.
        if doc.pointer("/source/type").and_then(Value::as_str) == Some("inline") {
            doc["source"] = json!({ "type": "inline" });
        }
        doc
    }

    fn list_projection_fields(&self) -> Option<&'static [&'static str]> {
        Some(LIST_FIELDS)
    }
}
