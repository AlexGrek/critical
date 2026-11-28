//! Unauthenticated static-file endpoint: GET /v1/static/{*path}
//!
//! Streams processed principal WebP images directly from the object store without
//! buffering full files in memory. Only public principal media directories are exposed:
//!
//! - `user_avatars/` / `user_wallpapers/`
//! - `group_avatars/` / `group_wallpapers/`
//! - `service_account_avatars/` / `service_account_wallpapers/`
//! - `pipeline_account_avatars/` / `pipeline_account_wallpapers/`
//!
//! All files in these directories are ULID-named (`{ulid}_hd.webp`, `{ulid}_thumb.webp`),
//! making URLs immutable and unguessable in practice.
//!
//! # Caching & Conditional GET
//! Responses carry `Cache-Control: public, max-age=31536000, immutable` and a strong
//! `ETag`. When `If-None-Match` matches the computed `ETag`, `304 Not Modified` is
//! returned immediately with zero object-store I/O.

use std::sync::Arc;

use axum::{
    body::Body,
    extract::{Path, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
};

use crate::{error::AppError, state::AppState};

const ALLOWED_STATIC_PREFIXES: &[&str] = &[
    "user_avatars/",
    "user_wallpapers/",
    "group_avatars/",
    "group_wallpapers/",
    "service_account_avatars/",
    "service_account_wallpapers/",
    "pipeline_account_avatars/",
    "pipeline_account_wallpapers/",
];

const IMMUTABLE_CACHE_CONTROL: &str = "public, max-age=31536000, immutable";

/// RFC 9110 weak entity-tag comparison for `If-None-Match` against a quoted strong `ETag`
/// (e.g. `"\"user_avatars/01jz..._hd.webp\""`).
///
/// Deliberately ignores bare `*` so `If-None-Match: *` never synthesizes `304` for a
/// nonexistent ULID without checking storage.
pub(crate) fn if_none_match_matches(headers: &HeaderMap, strong_etag: &str) -> bool {
    for val in headers.get_all(header::IF_NONE_MATCH) {
        let Ok(raw) = val.to_str() else {
            continue;
        };
        for candidate in raw.split(',') {
            let trimmed = candidate.trim();
            if trimmed.is_empty() || trimmed == "*" {
                continue;
            }
            let normalized = trimmed
                .strip_prefix("W/")
                .or_else(|| trimmed.strip_prefix("w/"))
                .unwrap_or(trimmed);
            if normalized == strong_etag {
                return true;
            }
        }
    }
    false
}

/// GET /v1/static/{*path}
pub async fn serve_static(
    Path(path): Path<String>,
    headers: HeaderMap,
    State(state): State<Arc<AppState>>,
) -> Result<impl IntoResponse, AppError> {
    let Some(filename) = ALLOWED_STATIC_PREFIXES
        .iter()
        .find_map(|prefix| path.strip_prefix(prefix))
    else {
        return Err(AppError::not_found("not found"));
    };

    // Reject path traversal, nested paths, or non-WebP artifacts before touching storage.
    if filename.is_empty()
        || filename.contains("..")
        || filename.contains('/')
        || filename.contains('\\')
        || !filename.ends_with(".webp")
    {
        return Err(AppError::not_found("not found"));
    }

    let store = state
        .objectstore
        .as_ref()
        .as_ref()
        .ok_or_else(|| AppError::not_found("not found"))?;

    let etag = format!("\"{path}\"");
    if if_none_match_matches(&headers, &etag) {
        let not_modified = Response::builder()
            .status(StatusCode::NOT_MODIFIED)
            .header(header::ETAG, etag)
            .header(header::CACHE_CONTROL, IMMUTABLE_CACHE_CONTROL)
            .body(Body::empty())
            .expect("304 response builder is infallible");
        return Ok(not_modified);
    }

    let (size, stream) = store
        .get_stream(&path)
        .await
        .map_err(|_| AppError::not_found("not found"))?;

    if size == 0 {
        return Err(AppError::not_found("not found"));
    }

    let response = Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "image/webp")
        .header(header::CONTENT_LENGTH, size.to_string())
        .header(header::ETAG, etag)
        .header(header::CACHE_CONTROL, IMMUTABLE_CACHE_CONTROL)
        .body(Body::from_stream(stream))
        .expect("static response builder is infallible");

    Ok(response)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    #[test]
    fn test_if_none_match_strong_and_weak() {
        let etag = "\"user_avatars/01jz_hd.webp\"";

        let mut h = HeaderMap::new();
        h.insert(
            header::IF_NONE_MATCH,
            HeaderValue::from_static("\"other\", W/\"user_avatars/01jz_hd.webp\""),
        );
        assert!(if_none_match_matches(&h, etag));

        let mut h_star = HeaderMap::new();
        h_star.insert(header::IF_NONE_MATCH, HeaderValue::from_static("*"));
        assert!(!if_none_match_matches(&h_star, etag));
    }
}
