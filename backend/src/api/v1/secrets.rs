//! Project secret actions beyond plain CRUD.
//!
//! Every project secret is handed to every pipeline shell call, so anyone who can start a
//! pipeline run can already read the values from inside a step. Revealing a secret therefore
//! requires `READ` on the project's `secrets` scope and `CREATE` on its `pipelines` scope.
//! Denials return 404.

use std::sync::Arc;

use axum::{
    Json,
    extract::{Path, State},
};
use serde::Serialize;
use serde_json::Value;

use crit_shared::event_models::EventPriority;
use crit_shared::project_secrets::AgentCredential;
use crit_shared::util_models::Permissions;

use crate::{
    controllers::gitops_controller::{KindController, parse_acl},
    error::AppError,
    middleware::auth::AuthenticatedUser,
    state::AppState,
};

use super::scoped_gitops::{resolve_auth, validate_project};

#[derive(Serialize)]
pub struct RevealedSecret {
    pub id: String,
    pub hash_code: Option<String>,
    pub credential: AgentCredential,
}

/// POST /v1/projects/{project}/secrets/{id}/reveal
pub async fn reveal(
    AuthenticatedUser(user_id): AuthenticatedUser,
    Path((project_id, id)): Path<(String, String)>,
    State(state): State<Arc<AppState>>,
) -> Result<Json<RevealedSecret>, AppError> {
    let not_found = || AppError::not_found(format!("secrets/{id}"));
    let project = validate_project(&state, &project_id).await?;
    let secrets = &state.controller.project_secret;
    let doc = state
        .db
        .generic_get_scoped("secrets", &project_id, &secrets.scoped_db_key(&project_id, &id))
        .await?
        .ok_or_else(not_found)?;
    let (principals, super_bypass) = resolve_auth(&state, &user_id, secrets.super_permission()).await?;
    if !super_bypass {
        let project_acl = parse_acl(&project).ok();
        let pipelines = state.controller.for_kind("pipelines");
        let allowed = secrets.check_hybrid_acl(&doc, &principals, Permissions::READ, project_acl.as_ref())
            && pipelines.check_hybrid_acl(&Value::Null, &principals, Permissions::CREATE, project_acl.as_ref());
        if !allowed {
            log::debug!("[ACL] secrets: reveal denied for user={user_id} on secrets/{id} in {project_id}");
            return Err(not_found());
        }
    }
    let credential = secrets.reveal(&doc)?;
    state
        .events
        .entity_lifecycle(
            EventPriority::Note,
            &user_id,
            &format!("secrets/{project_id}:{id}"),
            "revealed",
            None,
        )
        .await;
    Ok(Json(RevealedSecret {
        id,
        hash_code: doc["hash_code"].as_str().map(str::to_string),
        credential,
    }))
}
