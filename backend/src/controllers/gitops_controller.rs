use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Value, json};

use crate::db::ArangoDb;
use crate::error::AppError;
use crate::middleware::auth::Auth;
use crit_shared::util_models::{AccessControlList, AccessControlStore, Permissions};

// ---------------------------------------------------------------------------
// KindController trait
// ---------------------------------------------------------------------------

/// Collection and foreign key used when scoped resources share a parent ACL.
#[derive(Clone, Copy)]
pub struct ScopedAclParent {
    pub collection: &'static str,
    pub key_field: &'static str,
}

/// Trait that each kind-specific controller implements to handle authorization
/// and document transformation for the generic gitops API.
#[async_trait]
pub trait KindController: Send + Sync {
    /// Check if a user can read a document of this kind.
    async fn can_read(&self, user_id: &str, doc: Option<&Value>) -> Result<bool, AppError>;

    /// Check if a user can write (create/update/delete) a document of this kind.
    async fn can_write(&self, user_id: &str, doc: Option<&Value>) -> Result<bool, AppError>;

    /// Convert an external gitops request body to an internal ArangoDB document.
    fn to_internal(&self, body: Value, auth: &Auth) -> Result<Value, AppError>;

    /// Convert an internal ArangoDB document to the external gitops representation.
    fn to_external(&self, doc: Value) -> Value;

    /// Check if a user can create a new document of this kind.
    /// Receives the request body so controllers can inspect the target resource
    /// (e.g. MembershipController checks the target group's ACL).
    /// Default delegates to can_write(user_id, None).
    async fn can_create(&self, user_id: &str, _body: &Value) -> Result<bool, AppError> {
        self.can_write(user_id, None).await
    }

    /// Prepare a document body before creation. The default implementation
    /// injects common fields (labels, annotations, state audit timestamps).
    /// Override to add kind-specific setup (e.g. ACL), but call
    /// `inject_create_defaults(body, user_id)` first.
    fn prepare_create(&self, body: &mut Value, user_id: &str) {
        inject_create_defaults(body, user_id);
    }

    /// Called after a document is successfully created. Used for post-creation
    /// setup (e.g. inserting creator as group member).
    /// Default is a no-op.
    async fn after_create(&self, _key: &str, _user_id: &str, _db: &ArangoDb) -> Result<(), AppError> {
        Ok(())
    }

    /// Called after a document is deleted. Used for cascade cleanup.
    /// Default is a no-op.
    async fn after_delete(&self, _key: &str, _db: &ArangoDb) -> Result<(), AppError> {
        // TODO: log any errors here explicitly, as after_delete may break data integrity and should be treated as major error if it does
        Ok(())
    }

    /// Called after a document is updated/upserted. Used for post-update checks
    /// (e.g. empty-group deletion).
    /// Default is a no-op.
    async fn after_update(&self, _key: &str, _db: &ArangoDb) -> Result<(), AppError> {
        // TODO: if it can fail, log it explicitly, as after_update may break data integrity and should be treated as major error if it does
        Ok(())
    }

    /// Convert an internal ArangoDB document to the external representation
    /// suitable for list responses (brief/summary view).
    /// Default delegates to `to_external`.
    fn to_list_external(&self, doc: Value) -> Value {
        self.to_external(doc)
    }

    /// Return the ArangoDB field names to fetch for list queries (projection).
    /// `None` means fetch all fields (no projection).
    /// Fields should use ArangoDB names (e.g. `_key`, not `id`).
    fn list_projection_fields(&self) -> Option<&'static [&'static str]> {
        None
    }

    /// Whether this resource kind is project-scoped.
    /// Scoped resources live under `/v1/projects/{project}/{kind}`.
    /// Defaults to `false`; override to `true` for project-scoped kinds.
    /// `DefaultKindController` returns `true` so that ad-hoc / unregistered kinds
    /// can be used as scoped resources without a dedicated controller.
    fn is_scoped(&self) -> bool {
        false
    }

    /// When set, the parent project's ACL is authoritative, with entries filtered
    /// to this scope. These resources are accessible only through project routes.
    fn project_acl_scope(&self) -> Option<&'static str> {
        None
    }

    /// Whether a scoped ACL document can override the project's grants.
    fn uses_resource_acl(&self) -> bool {
        self.project_acl_scope().is_none()
    }

    fn scoped_acl_parent(&self) -> Option<ScopedAclParent> {
        None
    }

    fn scoped_parent_key(&self, _project_id: &str, _doc: &Value) -> Option<String> {
        None
    }

    async fn load_scoped_acl_parent(
        &self,
        db: &ArangoDb,
        project_id: &str,
        doc: &Value,
    ) -> Result<Option<Value>, AppError> {
        let Some(parent) = self.scoped_acl_parent() else {
            return Ok(None);
        };
        let key = self.scoped_parent_key(project_id, doc)
            .ok_or_else(|| AppError::not_found(parent.collection))?;
        db.generic_get_scoped(parent.collection, project_id, &key)
            .await?
            .map(Some)
            .ok_or_else(|| AppError::not_found(parent.collection))
    }

    /// Prepare a scoped write after its project and parent ACLs have been checked.
    async fn prepare_scoped_write(
        &self,
        _body: &mut Value,
        _existing: Option<&Value>,
        _parent: Option<&Value>,
    ) -> Result<(), AppError> {
        Ok(())
    }

    fn check_project_acl(
        &self,
        project_acl: Option<&AccessControlStore>,
        principals: &[String],
        required: Permissions,
    ) -> bool {
        project_acl.is_some_and(|acl| match self.project_acl_scope() {
            Some(scope) => acl.check_permission_scoped(principals, required, scope),
            None => acl.check_permission(principals, required),
        })
    }

    /// Super-permission that short-circuits ACL checks for this kind.
    /// Return `None` to indicate no super-permission bypass (fully permissive for list).
    fn super_permission(&self) -> Option<&str> {
        None
    }

    /// Bitmask for READ permission used in AQL-level filtering.
    fn read_permission_bits(&self) -> u8 {
        Permissions::READ.bits()
    }

    fn scoped_fetch_permission(&self) -> Permissions {
        Permissions::READ
    }

    /// Bitmask for WRITE permission used in AQL-level filtering.
    fn write_permission_bits(&self) -> u8 {
        Permissions::MODIFY.bits()
    }

    /// Validate that all principals referenced in the document's ACL are allowed.
    /// For groups, this means every ACL principal must be a member (direct or transitive).
    /// Returns Ok(()) if valid, or a BadRequest error listing invalid principals.
    /// Default is a no-op (all principals allowed).
    async fn validate_acl_principals(&self, _body: &Value, _db: &ArangoDb) -> Result<(), AppError> {
        Ok(())
    }

    /// Compute the ArangoDB `_key` for a scoped resource.
    /// For most scoped resources the `_key` is just the resource id, but
    /// kinds that need global uniqueness across projects (e.g. ticket groups
    /// whose short code would collide) can override this to produce a
    /// composite key like `"{project}__{code}"`.
    ///
    /// Called by scoped handlers before any DB operation so the correct key
    /// is used consistently for create, get, update, upsert, delete.
    ///
    /// Default: returns `id` unchanged.
    fn scoped_db_key(&self, _project_id: &str, id: &str) -> String {
        id.to_string()
    }

    /// Check hybrid ACL permission for a single document.
    /// Uses the resource's own ACL if non-empty, otherwise falls back to
    /// the project's ACL, filtered by the kind's scope when configured.
    fn check_hybrid_acl(
        &self,
        doc: &Value,
        principals: &[String],
        required: Permissions,
        project_acl: Option<&AccessControlStore>,
    ) -> bool {
        if self.uses_resource_acl() {
            if let Some(list) = doc.pointer("/acl/list").and_then(Value::as_array) {
                if !list.is_empty() {
                    return parse_acl(doc).is_ok_and(|acl| acl.check_permission(principals, required));
                }
            }
        }
        self.check_project_acl(project_acl, principals, required)
    }
}

// ---------------------------------------------------------------------------
// Shared helpers (reusable by all controllers)
// ---------------------------------------------------------------------------

/// Rename `id` → `_key` in a JSON object.
pub fn rename_id_to_key(body: &mut Value) {
    if let Some(obj) = body.as_object_mut() {
        if let Some(id) = obj.remove("id") {
            obj.insert("_key".to_string(), id);
        }
    }
}

/// Rename `_key` → `id` and strip ArangoDB internal fields (`_id`, `_rev`).
pub fn rename_key_to_id(doc: &mut Value) {
    if let Some(obj) = doc.as_object_mut() {
        if let Some(key) = obj.remove("_key") {
            obj.insert("id".to_string(), key);
        }
        obj.remove("_id");
        obj.remove("_rev");
    }
}

/// Standard `to_internal`: renames `id` → `_key`.
pub fn standard_to_internal(mut body: Value) -> Value {
    rename_id_to_key(&mut body);
    body
}

/// Standard `to_external`: renames `_key` → `id`, strips `_id`/`_rev`,
/// and ensures `labels` defaults to `{}` for documents created before the field existed.
pub fn standard_to_external(mut doc: Value) -> Value {
    rename_key_to_id(&mut doc);
    if let Some(obj) = doc.as_object_mut() {
        obj.entry("labels").or_insert_with(|| json!({}));
    }
    doc
}

/// Inject common creation defaults into a document body:
/// labels, annotations (empty if absent), and state audit timestamps.
pub fn inject_create_defaults(body: &mut Value, user_id: &str) {
    let Some(obj) = body.as_object_mut() else {
        return;
    };
    obj.entry("labels").or_insert_with(|| json!({}));
    obj.entry("annotations").or_insert_with(|| json!({}));
    let state = obj.entry("state").or_insert_with(|| json!({}));
    if let Some(state_obj) = state.as_object_mut() {
        state_obj
            .entry("created_at")
            .or_insert_with(|| json!(chrono::Utc::now().to_rfc3339()));
        state_obj
            .entry("created_by")
            .or_insert_with(|| json!(user_id));
        state_obj
            .entry("updated_at")
            .or_insert_with(|| json!(chrono::Utc::now().to_rfc3339()));
    }
}

/// Strip any top-level fields from a JSON object that are not in the allowlist.
/// Used by `to_internal` in each controller to reject arbitrary extra fields
/// before writing to the database.
pub fn strip_unknown_fields(body: &mut Value, allowed: &[&str]) {
    if let Some(obj) = body.as_object_mut() {
        obj.retain(|k, _| allowed.contains(&k.as_str()));
    }
}

/// Filter a JSON object to only keep the given field names.
/// Used by `to_list_external` to produce brief representations.
pub fn filter_to_brief(mut value: Value, fields: &[&str]) -> Value {
    if let Some(obj) = value.as_object_mut() {
        obj.retain(|key, _| fields.contains(&key.as_str()));
    }
    value
}

/// Parse ACL from a raw JSON document.
/// Handles both numeric permissions (from gitops API) and string flags (from Rust serde).
pub fn parse_acl(doc: &Value) -> Result<AccessControlStore, ()> {
    let acl_val = doc.get("acl").ok_or(())?;
    let acl_obj = acl_val.as_object().ok_or(())?;

    let list = acl_obj
        .get("list")
        .and_then(|v| v.as_array())
        .ok_or(())?;

    let mut entries = Vec::new();
    for entry in list {
        let permissions = match entry.get("permissions") {
            Some(Value::Number(n)) => {
                let bits = n.as_u64().ok_or(())? as u8;
                Permissions::from_bits(bits).ok_or(())?
            }
            Some(Value::String(_)) => {
                // Bitflags 2.x serde format: "FETCH | LIST | NOTIFY"
                serde_json::from_value::<Permissions>(
                    entry.get("permissions").cloned().unwrap(),
                )
                .map_err(|_| ())?
            }
            _ => return Err(()),
        };

        let principals = entry
            .get("principals")
            .and_then(|v| v.as_array())
            .ok_or(())?
            .iter()
            .filter_map(|v| v.as_str().map(String::from))
            .collect();

        let scope = entry
            .get("scope")
            .and_then(|v| v.as_str())
            .map(String::from);

        entries.push(AccessControlList {
            permissions,
            principals,
            scope,
        });
    }

    let last_mod_date = acl_obj
        .get("last_mod_date")
        .and_then(|v| v.as_str())
        .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
        .map(|dt| dt.with_timezone(&chrono::Utc))
        .unwrap_or_default();

    Ok(AccessControlStore {
        list: entries,
        last_mod_date,
    })
}

// ---------------------------------------------------------------------------
// DefaultKindController — permissive fallback for unknown kinds
// ---------------------------------------------------------------------------

pub struct DefaultKindController;

#[async_trait]
impl KindController for DefaultKindController {
    async fn can_read(&self, _user_id: &str, _doc: Option<&Value>) -> Result<bool, AppError> {
        Ok(true)
    }

    async fn can_write(&self, _user_id: &str, _doc: Option<&Value>) -> Result<bool, AppError> {
        Ok(true)
    }

    fn to_internal(&self, body: Value, _auth: &Auth) -> Result<Value, AppError> {
        Ok(standard_to_internal(body))
    }

    fn to_external(&self, doc: Value) -> Value {
        standard_to_external(doc)
    }

    /// Ad-hoc / unregistered kinds are treated as project-scoped resources so that
    /// new resource types can be used via the scoped endpoints without needing a
    /// dedicated controller. They still require the project ACL to allow access.
    fn is_scoped(&self) -> bool {
        true
    }
}

// ---------------------------------------------------------------------------
// GitopsController — dispatch to kind-specific controllers
// ---------------------------------------------------------------------------

pub struct GitopsController {
    pub db: Arc<ArangoDb>,
}

impl GitopsController {
    pub fn new(db: Arc<ArangoDb>) -> Self {
        Self { db }
    }
}
