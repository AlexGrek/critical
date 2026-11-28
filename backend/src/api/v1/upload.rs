//! Low-memory inline graphical upload & project-image endpoints.
//!
//! # Endpoints
//! 1. **Principal media**: `POST /v1/global/{kind}/{id}/upload/{upload_type}`
//!    - Supported `kind`: `users`, `groups`, `service_accounts`, `pipeline_accounts`
//!    - `upload_type`: `avatar` | `wallpaper`
//!    - Converts inline under `Semaphore(1)` via `libvips` directly to HD + thumb lossy WebP
//!      (no intermediate `raw_uploads/` or `unprocessed_images` round-trips).
//! 2. **Project-scoped image attachments**:
//!    - `POST   /v1/projects/{project}/images` — upload & generate 4 lossy WebP derivatives
//!    - `GET    /v1/projects/{project}/images` — list project image metadata (cursor-paginated)
//!    - `GET    /v1/projects/{project}/images/{id}?size=small|preview|large|thumb` — stream WebP
//!      with `ETag` / `If-None-Match` (`304 Not Modified`) and project ACL enforcement
//!    - `DELETE /v1/projects/{project}/images/{id}` — delete all derivatives + metadata record

use std::sync::Arc;

use axum::{
    Json,
    body::Body,
    extract::{Multipart, Path, Query, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
};
use bytes::{Bytes, BytesMut};
use chrono::Utc;
use serde::Deserialize;
use serde_json::{Value, json};
use ulid::Ulid;

use crate::{
    api::v1::gitops::ListQuery,
    api::v1::static_files::if_none_match_matches,
    cache,
    controllers::gitops_controller::{KindController, parse_acl, rename_key_to_id},
    error::AppError,
    middleware::auth::AuthenticatedUser,
    services::{
        image_processing::{self, ImageSizeIntent, MAX_UPLOAD_BYTES, UploadType},
        objectstore::ObjectStoreService,
    },
    state::AppState,
};
use crit_shared::event_models::EventPriority;
use crit_shared::util_models::{Permissions, PersistentFile, PersistentFileUri, super_permissions};

const PROJECT_IMAGE_CACHE_CONTROL: &str = "private, max-age=86400";
const PROJECT_IMAGE_VARY: &str = "Authorization, Cookie";

#[derive(Debug, Default, Deserialize)]
pub struct ServeProjectImageQuery {
    pub size: Option<String>,
}

// ---------------------------------------------------------------------------
// 1. Principal Media Upload: POST /v1/global/{kind}/{id}/upload/{upload_type}
// ---------------------------------------------------------------------------

pub async fn upload_media(
    AuthenticatedUser(caller_id): AuthenticatedUser,
    Path((kind, target_id, upload_type_str)): Path<(String, String, String)>,
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    mut multipart: Multipart,
) -> Result<impl IntoResponse, AppError> {
    log::debug!(
        "[upload] request: caller={caller_id} kind={kind} target={target_id} type={upload_type_str}"
    );

    let (collection, entity_dir_prefix) = match kind.as_str() {
        "users" => ("users", "user"),
        "groups" => ("groups", "group"),
        "service_accounts" => ("service_accounts", "service_account"),
        "pipeline_accounts" => ("pipeline_accounts", "pipeline_account"),
        _ => {
            log::debug!("[upload] rejected: unsupported kind={kind}");
            return Err(AppError::not_found(
                "upload not supported for this resource kind",
            ));
        }
    };

    let upload_type = match upload_type_str.as_str() {
        "avatar" => UploadType::Avatar,
        "wallpaper" => UploadType::Wallpaper,
        _ => {
            log::debug!("[upload] rejected: invalid upload_type={upload_type_str}");
            return Err(AppError::bad_request(
                "upload_type must be 'avatar' or 'wallpaper'",
            ));
        }
    };

    let storage_dir = format!("{entity_dir_prefix}_{}", upload_type.dir_suffix());
    let store = require_objectstore(&state)?;
    preflight_content_length(&headers)?;

    // Authorization + target existence check (always 404 on denial or missing entity).
    match collection {
        "users" => {
            check_user_upload_access(&state, &caller_id, &target_id).await?;
            if state.db.generic_get("users", &target_id).await?.is_none() {
                return Err(AppError::not_found("entity not found"));
            }
        }
        "groups" => {
            check_group_upload_access(&state, &caller_id, &target_id).await?;
        }
        "service_accounts" | "pipeline_accounts" => {
            check_acl_principal_upload_access(&state, collection, &caller_id, &target_id).await?;
        }
        _ => unreachable!(),
    }

    // Stream-read multipart file chunk-by-chunk with strict byte cap.
    let (raw_bytes, original_filename) = read_file_field(&mut multipart).await?;
    let (fmt, _) = image_processing::preflight_validate(&raw_bytes)
        .map_err(|e| AppError::bad_request(e.to_string()))?;

    // Inline conversion gated by Semaphore(1); permit released right after CPU work finishes.
    let processed = {
        let _permit = state
            .image_processing_semaphore
            .acquire()
            .await
            .map_err(|_| {
                AppError::Internal(anyhow::anyhow!("image processing semaphore closed"))
            })?;

        tokio::task::spawn_blocking(move || {
            image_processing::process_principal_image(raw_bytes, upload_type)
        })
        .await
        .map_err(|e| AppError::Internal(anyhow::anyhow!("image worker join error: {e}")))?
        .map_err(|e| AppError::bad_request(e.to_string()))?
    };

    let ulid = Ulid::new().to_string().to_lowercase();
    let hd_path = format!("{storage_dir}/{ulid}_hd.webp");
    let thumb_path = format!("{storage_dir}/{ulid}_thumb.webp");
    let total_size_bytes = processed.hd_size_bytes + processed.thumb_size_bytes;

    store.put(&hd_path, processed.hd).await.map_err(|e| {
        log::error!("[upload] failed to store HD image {hd_path}: {e}");
        AppError::Internal(anyhow::anyhow!("failed to store processed image"))
    })?;

    if let Err(e) = store.put(&thumb_path, processed.thumb).await {
        log::error!("[upload] failed to store thumb image {thumb_path}: {e}");
        let _ = store.delete_ignore_missing(&hd_path).await;
        return Err(AppError::Internal(anyhow::anyhow!(
            "failed to store processed thumbnail"
        )));
    }

    let pf = PersistentFile {
        id: ulid.clone(),
        category: storage_dir.clone(),
        relation_type: "principal".to_string(),
        owner: target_id.clone(),
        project: None,
        original_filename,
        width: Some(processed.hd_width),
        height: Some(processed.hd_height),
        format: "webp".to_string(),
        sizes: vec!["hd".to_string(), "thumb".to_string()],
        total_size_bytes,
        filenames: vec![hd_path.clone(), thumb_path.clone()],
        uri: PersistentFileUri {
            hd: format!("{ulid}_hd.webp"),
            thumb: format!("{ulid}_thumb.webp"),
            preview: None,
            small: None,
        },
        created_at: Utc::now(),
    };

    let pf_doc = serde_json::to_value(&pf).map_err(AppError::from)?;
    if let Err(e) = state.db.generic_create("persistent_files", pf_doc).await {
        log::error!("[upload] failed to create persistent_files/{ulid}: {e}");
        let _ = store.delete_ignore_missing(&hd_path).await;
        let _ = store.delete_ignore_missing(&thumb_path).await;
        return Err(AppError::Internal(e));
    }

    let ulid_field = match upload_type {
        UploadType::Avatar => "avatar_ulid",
        UploadType::Wallpaper => "wallpaper_ulid",
    };
    state
        .db
        .patch_entity_image_ulid(collection, &target_id, ulid_field, Some(&ulid))
        .await?;

    // Evict cached PrincipalInfo so /v1/principals/resolve reflects new avatars immediately.
    state
        .cache
        .invalidate(cache::PRINCIPAL_INFO_CACHE, &target_id)
        .await;

    state
        .events
        .objectstore_event(
            EventPriority::Minor,
            Some(&caller_id),
            vec![format!("{kind}/{target_id}")],
            Some(json!({
                "action": "upload",
                "upload_type": upload_type_str,
                "ulid": ulid,
                "input_format": fmt.extension(),
                "total_size_bytes": total_size_bytes,
            })),
        )
        .await;

    log::info!(
        "[upload] inline WebP upload complete: ulid={ulid} ({total_size_bytes}B) for {kind}/{target_id} by {caller_id}"
    );

    Ok((StatusCode::CREATED, Json(json!({ "ulid": ulid }))))
}

// ---------------------------------------------------------------------------
// 2. Project-Scoped Image Attachments: /v1/projects/{project}/images
// ---------------------------------------------------------------------------

/// POST /v1/projects/{project}/images
pub async fn upload_project_image(
    AuthenticatedUser(caller_id): AuthenticatedUser,
    Path(project_id): Path<String>,
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    mut multipart: Multipart,
) -> Result<impl IntoResponse, AppError> {
    log::debug!("[project_images] upload request: caller={caller_id} project={project_id}");

    let store = require_objectstore(&state)?;
    preflight_content_length(&headers)?;

    // Require CREATE or MODIFY on project (scoped to "images", "*", or unscoped) or ADM_GODMODE.
    check_project_image_write_access(&state, &caller_id, &project_id, true).await?;

    let (raw_bytes, original_filename) = read_file_field(&mut multipart).await?;
    let (fmt, _) = image_processing::preflight_validate(&raw_bytes)
        .map_err(|e| AppError::bad_request(e.to_string()))?;

    let processed = {
        let _permit = state
            .image_processing_semaphore
            .acquire()
            .await
            .map_err(|_| {
                AppError::Internal(anyhow::anyhow!("image processing semaphore closed"))
            })?;

        tokio::task::spawn_blocking(move || image_processing::process_attachment_image(raw_bytes))
            .await
            .map_err(|e| AppError::Internal(anyhow::anyhow!("image worker join error: {e}")))?
            .map_err(|e| AppError::bad_request(e.to_string()))?
    };

    let ulid = Ulid::new().to_string().to_lowercase();
    let scaled_path = format!("project_images/{project_id}/{ulid}_scaled.webp");
    let preview_path = format!("project_images/{project_id}/{ulid}_preview.webp");
    let small_path = format!("project_images/{project_id}/{ulid}_small.webp");
    let thumb_path = format!("project_images/{project_id}/{ulid}_thumb.webp");
    let total_size_bytes = processed.total_size_bytes();
    let scaled_width = processed.scaled_width;
    let scaled_height = processed.scaled_height;

    let all_paths = [
        scaled_path.clone(),
        preview_path.clone(),
        small_path.clone(),
        thumb_path.clone(),
    ];

    let writes = [
        (&scaled_path, processed.scaled),
        (&preview_path, processed.preview),
        (&small_path, processed.small),
        (&thumb_path, processed.thumb),
    ];

    let mut written: Vec<&str> = Vec::with_capacity(4);
    for (path, payload) in writes {
        if let Err(e) = store.put(path, payload).await {
            log::error!("[project_images] failed storing derivative {path}: {e}");
            for prev in written {
                let _ = store.delete_ignore_missing(prev).await;
            }
            return Err(AppError::Internal(anyhow::anyhow!(
                "failed to store image derivative"
            )));
        }
        written.push(path);
    }

    let pf = PersistentFile {
        id: ulid.clone(),
        category: "project_images".to_string(),
        relation_type: "project".to_string(),
        owner: caller_id.clone(),
        project: Some(project_id.clone()),
        original_filename: original_filename.clone(),
        width: Some(scaled_width),
        height: Some(scaled_height),
        format: "webp".to_string(),
        sizes: vec![
            "large".to_string(),
            "preview".to_string(),
            "small".to_string(),
            "thumb".to_string(),
        ],
        total_size_bytes,
        filenames: all_paths.to_vec(),
        uri: PersistentFileUri {
            hd: format!("{ulid}_scaled.webp"),
            thumb: format!("{ulid}_thumb.webp"),
            preview: Some(format!("{ulid}_preview.webp")),
            small: Some(format!("{ulid}_small.webp")),
        },
        created_at: Utc::now(),
    };

    let pf_doc = serde_json::to_value(&pf).map_err(AppError::from)?;
    if let Err(e) = state
        .db
        .generic_create("persistent_files", pf_doc.clone())
        .await
    {
        log::error!("[project_images] failed creating persistent_files/{ulid}: {e}");
        for path in &all_paths {
            let _ = store.delete_ignore_missing(path).await;
        }
        return Err(AppError::Internal(e));
    }

    state
        .events
        .objectstore_event(
            EventPriority::Minor,
            Some(&caller_id),
            vec![
                format!("projects/{project_id}"),
                format!("project_images/{ulid}"),
            ],
            Some(json!({
                "action": "upload_project_image",
                "project": project_id,
                "ulid": ulid,
                "input_format": fmt.extension(),
                "total_size_bytes": total_size_bytes,
            })),
        )
        .await;

    let response_body = format_project_image_external(pf_doc, &project_id);
    Ok((StatusCode::CREATED, Json(response_body)))
}

/// GET /v1/projects/{project}/images
pub async fn list_project_images(
    AuthenticatedUser(caller_id): AuthenticatedUser,
    Path(project_id): Path<String>,
    Query(query): Query<ListQuery>,
    State(state): State<Arc<AppState>>,
) -> Result<impl IntoResponse, AppError> {
    check_project_image_read_access(&state, &caller_id, &project_id, Permissions::LIST).await?;

    let result = state
        .db
        .list_project_images(&project_id, query.limit, query.cursor.as_deref())
        .await?;

    let items: Vec<Value> = result
        .docs
        .into_iter()
        .map(|doc| format_project_image_external(doc, &project_id))
        .collect();

    if query.limit.is_some() {
        let mut response = json!({
            "items": items,
            "has_more": result.has_more,
        });
        if let Some(cursor) = result.next_cursor {
            response["next_cursor"] = Value::String(cursor);
        }
        Ok(Json(response))
    } else {
        Ok(Json(json!({ "items": items })))
    }
}

/// GET /v1/projects/{project}/images/{id}?size=small|preview|large|thumb
pub async fn serve_project_image(
    AuthenticatedUser(caller_id): AuthenticatedUser,
    Path((project_id, image_id)): Path<(String, String)>,
    Query(query): Query<ServeProjectImageQuery>,
    headers: HeaderMap,
    State(state): State<Arc<AppState>>,
) -> Result<impl IntoResponse, AppError> {
    let intent = match query.size.as_deref() {
        None | Some("") => ImageSizeIntent::Small,
        Some(raw) => ImageSizeIntent::parse(raw).map_err(|_| {
            AppError::bad_request(
                "invalid 'size' query parameter (expected: small, preview, large, thumb)",
            )
        })?,
    };

    validate_ulid_segment(&image_id)?;

    let store = state
        .objectstore
        .as_ref()
        .as_ref()
        .ok_or_else(|| AppError::not_found("not found"))?;

    check_project_image_read_access(&state, &caller_id, &project_id, Permissions::FETCH).await?;
    let _doc = load_verified_project_image(&state, &project_id, &image_id).await?;

    let etag = format!("\"{image_id}{}\"", intent.suffix());
    if if_none_match_matches(&headers, &etag) {
        let not_modified = Response::builder()
            .status(StatusCode::NOT_MODIFIED)
            .header(header::ETAG, etag)
            .header(header::CACHE_CONTROL, PROJECT_IMAGE_CACHE_CONTROL)
            .header(header::VARY, PROJECT_IMAGE_VARY)
            .body(Body::empty())
            .expect("304 response builder is infallible");
        return Ok(not_modified);
    }

    let primary_key = format!("project_images/{project_id}/{image_id}{}", intent.suffix());
    let stream_res = match store.get_stream(&primary_key).await {
        Ok(ok) => Ok(ok),
        Err(_) if intent != ImageSizeIntent::Small => {
            let fallback_key = format!("project_images/{project_id}/{image_id}_small.webp");
            store.get_stream(&fallback_key).await
        }
        Err(e) => Err(e),
    };

    let (size, stream) = stream_res.map_err(|_| AppError::not_found("image not found"))?;
    if size == 0 {
        return Err(AppError::not_found("image not found"));
    }

    let response = Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "image/webp")
        .header(header::CONTENT_LENGTH, size.to_string())
        .header(header::ETAG, etag)
        .header(header::CACHE_CONTROL, PROJECT_IMAGE_CACHE_CONTROL)
        .header(header::VARY, PROJECT_IMAGE_VARY)
        .body(Body::from_stream(stream))
        .expect("project image response builder is infallible");

    Ok(response)
}

/// DELETE /v1/projects/{project}/images/{id}
pub async fn delete_project_image(
    AuthenticatedUser(caller_id): AuthenticatedUser,
    Path((project_id, image_id)): Path<(String, String)>,
    State(state): State<Arc<AppState>>,
) -> Result<impl IntoResponse, AppError> {
    validate_ulid_segment(&image_id)?;
    let store = require_objectstore(&state)?;

    // Deletion requires MODIFY on project (scoped to "images", "*", or unscoped) or ADM_GODMODE.
    check_project_image_write_access(&state, &caller_id, &project_id, false).await?;
    let doc = load_verified_project_image(&state, &project_id, &image_id).await?;

    if let Some(filenames) = doc.get("filenames").and_then(Value::as_array) {
        for path_val in filenames {
            if let Some(path) = path_val.as_str() {
                let _ = store.delete_ignore_missing(path).await;
            }
        }
    } else {
        for suffix in [
            "_scaled.webp",
            "_preview.webp",
            "_small.webp",
            "_thumb.webp",
        ] {
            let path = format!("project_images/{project_id}/{image_id}{suffix}");
            let _ = store.delete_ignore_missing(&path).await;
        }
    }

    state
        .db
        .generic_delete("persistent_files", &image_id)
        .await?;

    state
        .events
        .objectstore_event(
            EventPriority::Minor,
            Some(&caller_id),
            vec![
                format!("projects/{project_id}"),
                format!("project_images/{image_id}"),
            ],
            Some(json!({
                "action": "delete_project_image",
                "project": project_id,
                "ulid": image_id,
            })),
        )
        .await;

    Ok(StatusCode::NO_CONTENT)
}

// ---------------------------------------------------------------------------
// Internal helpers
// ---------------------------------------------------------------------------

fn require_objectstore(state: &AppState) -> Result<ObjectStoreService, AppError> {
    state.objectstore.as_ref().as_ref().cloned().ok_or_else(|| {
        log::error!("[upload] object store not configured");
        AppError::bad_request("object store not configured on this server")
    })
}

fn preflight_content_length(headers: &HeaderMap) -> Result<(), AppError> {
    if let Some(cl) = headers.get(header::CONTENT_LENGTH) {
        if let Ok(size) = cl.to_str().unwrap_or("0").parse::<usize>() {
            if size > MAX_UPLOAD_BYTES + 64 * 1024 {
                return Err(AppError::bad_request(format!(
                    "request body too large (max {} MB)",
                    MAX_UPLOAD_BYTES / 1024 / 1024
                )));
            }
        }
    }
    Ok(())
}

fn validate_ulid_segment(id: &str) -> Result<(), AppError> {
    if id.is_empty()
        || id.len() > 64
        || id.contains("..")
        || id.contains('/')
        || id.contains('\\')
        || !id.chars().all(|c| c.is_ascii_alphanumeric())
    {
        return Err(AppError::not_found("image not found"));
    }
    Ok(())
}

fn sanitize_filename(raw: Option<&str>) -> Option<String> {
    let raw = raw?.trim();
    let basename = raw.rsplit(['/', '\\']).next().unwrap_or(raw).trim();
    let cleaned: String = basename
        .chars()
        .filter(|c| !c.is_control())
        .take(200)
        .collect();
    if cleaned.is_empty() {
        None
    } else {
        Some(cleaned)
    }
}

/// Stream-read the `"file"` multipart field chunk-by-chunk, enforcing `MAX_UPLOAD_BYTES`
/// before buffering so oversized uploads are aborted immediately with minimal RAM usage.
async fn read_file_field(multipart: &mut Multipart) -> Result<(Bytes, Option<String>), AppError> {
    while let Some(mut field) = multipart
        .next_field()
        .await
        .map_err(|e| AppError::bad_request(format!("multipart parse error: {e}")))?
    {
        if field.name().unwrap_or("") != "file" {
            // Drain non-file fields without buffering them in memory.
            let mut drained = 0usize;
            while let Some(chunk) = field
                .chunk()
                .await
                .map_err(|e| AppError::bad_request(format!("multipart read error: {e}")))?
            {
                drained = drained.saturating_add(chunk.len());
                if drained > 64 * 1024 {
                    return Err(AppError::bad_request("non-file multipart field too large"));
                }
            }
            continue;
        }

        let original_filename = sanitize_filename(field.file_name());
        let mut buf = BytesMut::new();
        while let Some(chunk) = field
            .chunk()
            .await
            .map_err(|e| AppError::bad_request(format!("failed to read file field: {e}")))?
        {
            if buf.len().saturating_add(chunk.len()) > MAX_UPLOAD_BYTES {
                return Err(AppError::bad_request(format!(
                    "file too large (max {} MB)",
                    MAX_UPLOAD_BYTES / 1024 / 1024
                )));
            }
            buf.extend_from_slice(&chunk);
        }

        if buf.is_empty() {
            return Err(AppError::bad_request(
                "empty 'file' field in multipart body",
            ));
        }

        return Ok((buf.freeze(), original_filename));
    }

    Err(AppError::bad_request(
        "missing 'file' field in multipart body",
    ))
}

fn format_project_image_external(mut doc: Value, project_id: &str) -> Value {
    rename_key_to_id(&mut doc);
    if let Some(obj) = doc.as_object_mut() {
        obj.remove("filenames");
        if let Some(id) = obj.get("id").and_then(Value::as_str).map(String::from) {
            obj.insert("ulid".to_string(), Value::String(id.clone()));
            obj.insert(
                "url".to_string(),
                Value::String(format!("/api/v1/projects/{project_id}/images/{id}")),
            );
        }
    }
    doc
}

async fn load_verified_project_image(
    state: &AppState,
    project_id: &str,
    image_id: &str,
) -> Result<Value, AppError> {
    let doc = state
        .db
        .generic_get("persistent_files", image_id)
        .await?
        .ok_or_else(|| AppError::not_found("image not found"))?;

    let is_project_image = doc.get("category").and_then(Value::as_str) == Some("project_images")
        && doc.get("project").and_then(Value::as_str) == Some(project_id);

    if !is_project_image {
        return Err(AppError::not_found("image not found"));
    }
    Ok(doc)
}

async fn check_project_image_read_access(
    state: &AppState,
    caller_id: &str,
    project_id: &str,
    required: Permissions,
) -> Result<(), AppError> {
    let project_doc = state
        .db
        .generic_get("projects", project_id)
        .await?
        .ok_or_else(|| AppError::not_found(format!("projects/{project_id}")))?;

    if state.has_godmode(caller_id).await.unwrap_or(false) {
        return Ok(());
    }

    let principals = state.get_cached_principals(caller_id).await?;
    let allowed = parse_acl(&project_doc)
        .is_ok_and(|acl| acl.check_permission_scoped(&principals, required, "images"));

    if !allowed {
        return Err(AppError::not_found(format!("projects/{project_id}")));
    }
    Ok(())
}

async fn check_project_image_write_access(
    state: &AppState,
    caller_id: &str,
    project_id: &str,
    allow_create: bool,
) -> Result<(), AppError> {
    let project_doc = state
        .db
        .generic_get("projects", project_id)
        .await?
        .ok_or_else(|| AppError::not_found(format!("projects/{project_id}")))?;

    if state.has_godmode(caller_id).await.unwrap_or(false) {
        return Ok(());
    }

    let principals = state.get_cached_principals(caller_id).await?;
    let allowed = parse_acl(&project_doc).is_ok_and(|acl| {
        acl.check_permission_scoped(&principals, Permissions::MODIFY, "images")
            || (allow_create
                && acl.check_permission_scoped(&principals, Permissions::CREATE, "images"))
    });

    if !allowed {
        return Err(AppError::not_found(format!("projects/{project_id}")));
    }
    Ok(())
}

async fn check_user_upload_access(
    state: &AppState,
    caller_id: &str,
    target_id: &str,
) -> Result<(), AppError> {
    if caller_id == target_id {
        return Ok(());
    }
    if state.has_godmode(caller_id).await.unwrap_or(false) {
        return Ok(());
    }
    if state
        .db
        .has_permission(caller_id, super_permissions::ADM_USER_MANAGER)
        .await?
    {
        return Ok(());
    }
    Err(AppError::not_found("user not found"))
}

async fn check_group_upload_access(
    state: &AppState,
    caller_id: &str,
    target_id: &str,
) -> Result<(), AppError> {
    let doc = state
        .db
        .generic_get("groups", target_id)
        .await?
        .ok_or_else(|| AppError::not_found("group not found"))?;

    if state.has_godmode(caller_id).await.unwrap_or(false) {
        return Ok(());
    }

    if !state
        .controller
        .group
        .can_write(caller_id, Some(&doc))
        .await?
    {
        return Err(AppError::not_found("group not found"));
    }
    Ok(())
}

async fn check_acl_principal_upload_access(
    state: &AppState,
    collection: &str,
    caller_id: &str,
    target_id: &str,
) -> Result<(), AppError> {
    let doc = state
        .db
        .generic_get(collection, target_id)
        .await?
        .ok_or_else(|| AppError::not_found("entity not found"))?;

    if caller_id == target_id || state.has_godmode(caller_id).await.unwrap_or(false) {
        return Ok(());
    }
    if state
        .db
        .has_permission(caller_id, super_permissions::ADM_USER_MANAGER)
        .await?
    {
        return Ok(());
    }

    let principals = state.get_cached_principals(caller_id).await?;
    let allowed =
        parse_acl(&doc).is_ok_and(|acl| acl.check_permission(&principals, Permissions::MODIFY));
    if !allowed {
        return Err(AppError::not_found("entity not found"));
    }
    Ok(())
}
