use std::path::Path;
use std::sync::OnceLock;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use reqwest::multipart::{Form, Part};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Normalize a kind name to its plural API collection name.
/// Already-plural kinds are returned unchanged.
/// e.g. "group" → "groups", "groups" → "groups"
pub fn to_api_kind(kind: &str) -> String {
    if kind.ends_with('s') {
        kind.to_string()
    } else {
        format!("{}s", kind)
    }
}

/// Return the singular form of a kind name.
/// e.g. "groups" → "group", "group" → "group"
pub fn to_singular_kind(kind: &str) -> &str {
    kind.strip_suffix('s').unwrap_or(kind)
}

/// Resource kinds that are project-scoped (accessed via /v1/projects/{project}/{kind}).
/// These kinds cannot be listed/fetched via the global /v1/global/{kind} endpoint.
const SCOPED_KINDS: &[&str] = &[
    "ticketgroups",
    "tickets",
    "secrets",
    "pipelines",
    "pipeline_runs",
];

/// Returns true if `kind` (plural form) is a project-scoped resource.
pub fn is_scoped_kind(kind: &str) -> bool {
    SCOPED_KINDS.contains(&kind)
}

#[derive(Debug, Serialize)]
pub struct LoginRequest {
    pub user: String,
    pub password: String,
}

#[derive(Debug, Deserialize)]
pub struct LoginResponse {
    pub token: String,
}

#[derive(Debug, Deserialize)]
struct ApiErrorBody {
    error: ApiErrorDetail,
}

#[derive(Debug, Deserialize)]
struct ApiErrorDetail {
    message: String,
    #[allow(dead_code)]
    status: u16,
}

/// Structured HTTP error preserving the status code so callers (such as `--follow`
/// log polling) can distinguish transient server errors (408/429/5xx) from permanent
/// client errors (400/401/403/404/etc.).
#[derive(Debug)]
pub struct HttpStatusError {
    pub status: reqwest::StatusCode,
    pub message: Option<String>,
}

impl std::fmt::Display for HttpStatusError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.message {
            Some(message) => write!(f, "{message} ({})", self.status),
            None => write!(f, "request failed with status {}", self.status),
        }
    }
}

impl std::error::Error for HttpStatusError {}

/// Returns `true` if `err` represents a transient transport or server failure worth
/// retrying on idempotent polling requests (connection/TLS/timeout/body errors,
/// 408 Request Timeout, 429 Too Many Requests, or 5xx server errors).
pub fn is_transient_error(err: &anyhow::Error) -> bool {
    for cause in err.chain() {
        if let Some(status_err) = cause.downcast_ref::<HttpStatusError>() {
            let status = status_err.status;
            return status.is_server_error()
                || status == reqwest::StatusCode::REQUEST_TIMEOUT
                || status == reqwest::StatusCode::TOO_MANY_REQUESTS;
        }
        if let Some(req_err) = cause.downcast_ref::<reqwest::Error>() {
            return !req_err.is_builder() && !req_err.is_redirect();
        }
    }
    false
}

fn default_client() -> &'static reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(30))
            .pool_idle_timeout(Duration::from_secs(15))
            .tcp_keepalive(Duration::from_secs(15))
            .build()
            .expect("failed to build HTTP client")
    })
}

async fn response_error(resp: reqwest::Response) -> anyhow::Error {
    let status = resp.status();
    let message = resp
        .json::<ApiErrorBody>()
        .await
        .ok()
        .map(|body| body.error.message);
    HttpStatusError { status, message }.into()
}

pub async fn login(base_url: &str, user: &str, password: &str) -> Result<LoginResponse> {
    let url = format!("{}/api/v1/login", base_url.trim_end_matches('/'));

    let resp = default_client()
        .post(&url)
        .json(&LoginRequest {
            user: user.to_string(),
            password: password.to_string(),
        })
        .send()
        .await?;

    if resp.status().is_success() {
        Ok(resp.json::<LoginResponse>().await?)
    } else {
        let status = resp.status();
        match resp.json::<ApiErrorBody>().await {
            Ok(body) => bail!("{} ({})", body.error.message, status),
            Err(_) => bail!("login failed with status {}", status),
        }
    }
}

pub async fn list_kind(base_url: &str, token: &str, kind: &str) -> Result<Value> {
    let url = format!("{}/api/v1/global/{}", base_url.trim_end_matches('/'), kind);
    fetch_authenticated(&url, token).await
}

pub async fn get_kind(base_url: &str, token: &str, kind: &str, id: &str) -> Result<Value> {
    let url = format!(
        "{}/api/v1/global/{}/{}",
        base_url.trim_end_matches('/'),
        kind,
        id
    );
    fetch_authenticated(&url, token).await
}

/// Fetch an existing resource, returning `None` if it does not exist (404).
/// Other HTTP errors are returned as `Err`.
pub async fn try_get_kind(
    base_url: &str,
    token: &str,
    kind: &str,
    id: &str,
) -> Result<Option<Value>> {
    let url = format!(
        "{}/api/v1/global/{}/{}",
        base_url.trim_end_matches('/'),
        kind,
        id
    );
    let resp = default_client()
        .get(&url)
        .header("Authorization", format!("Bearer {}", token))
        .send()
        .await?;

    if resp.status().as_u16() == 404 {
        return Ok(None);
    }
    if resp.status().is_success() {
        return Ok(Some(resp.json::<Value>().await?));
    }
    Err(response_error(resp).await)
}

pub async fn apply_object(
    base_url: &str,
    token: &str,
    kind: &str,
    id: &str,
    body: Value,
) -> Result<Value> {
    let url = format!(
        "{}/api/v1/global/{}/{}",
        base_url.trim_end_matches('/'),
        kind,
        id
    );
    post_authenticated(&url, token, body).await
}

// ─── scoped (project-namespaced) API ─────────────────────────────────────────

pub async fn list_scoped_kind(
    base_url: &str,
    token: &str,
    project: &str,
    kind: &str,
) -> Result<Value> {
    let url = format!(
        "{}/api/v1/projects/{}/{}",
        base_url.trim_end_matches('/'),
        project,
        kind
    );
    fetch_authenticated(&url, token).await
}

pub async fn get_scoped_kind(
    base_url: &str,
    token: &str,
    project: &str,
    kind: &str,
    id: &str,
) -> Result<Value> {
    let url = format!(
        "{}/api/v1/projects/{}/{}/{}",
        base_url.trim_end_matches('/'),
        project,
        kind,
        id
    );
    fetch_authenticated(&url, token).await
}

/// Fetch a scoped resource, returning `None` if it does not exist (404).
/// Other HTTP errors are returned as `Err`.
pub async fn try_get_scoped_kind(
    base_url: &str,
    token: &str,
    project: &str,
    kind: &str,
    id: &str,
) -> Result<Option<Value>> {
    let url = format!(
        "{}/api/v1/projects/{}/{}/{}",
        base_url.trim_end_matches('/'),
        project,
        kind,
        id
    );
    let resp = default_client()
        .get(&url)
        .header("Authorization", format!("Bearer {}", token))
        .send()
        .await?;

    if resp.status().as_u16() == 404 {
        return Ok(None);
    }
    if resp.status().is_success() {
        return Ok(Some(resp.json::<Value>().await?));
    }
    Err(response_error(resp).await)
}

pub async fn apply_scoped_object(
    base_url: &str,
    token: &str,
    project: &str,
    kind: &str,
    id: &str,
    body: Value,
) -> Result<Value> {
    let url = format!(
        "{}/api/v1/projects/{}/{}/{}",
        base_url.trim_end_matches('/'),
        project,
        kind,
        id
    );
    post_authenticated(&url, token, body).await
}

pub async fn update_scoped_object(
    base_url: &str,
    token: &str,
    project: &str,
    kind: &str,
    id: &str,
    body: Value,
) -> Result<Value> {
    let url = format!(
        "{}/api/v1/projects/{project}/{kind}/{id}",
        base_url.trim_end_matches('/')
    );
    let response = default_client()
        .put(url)
        .bearer_auth(token)
        .json(&body)
        .send()
        .await?;
    if response.status().is_success() {
        return Ok(response.json().await?);
    }
    Err(response_error(response).await)
}

pub async fn delete_scoped_object(
    base_url: &str,
    token: &str,
    project: &str,
    kind: &str,
    id: &str,
) -> Result<()> {
    let url = format!(
        "{}/api/v1/projects/{}/{}/{}",
        base_url.trim_end_matches('/'),
        project,
        kind,
        id
    );
    let response = default_client()
        .delete(url)
        .bearer_auth(token)
        .send()
        .await?;
    if response.status().is_success() {
        return Ok(());
    }
    Err(response_error(response).await)
}

// ─── graphical media & project images API ───────────────────────────────────

pub async fn upload_principal_media(
    base_url: &str,
    token: &str,
    kind: &str,
    id: &str,
    upload_type: &str,
    file_path: &Path,
) -> Result<Value> {
    let url = format!(
        "{}/api/v1/global/{kind}/{id}/upload/{upload_type}",
        base_url.trim_end_matches('/')
    );
    post_multipart_file(&url, token, file_path).await
}

pub async fn upload_project_image(
    base_url: &str,
    token: &str,
    project: &str,
    file_path: &Path,
) -> Result<Value> {
    let url = format!(
        "{}/api/v1/projects/{project}/images",
        base_url.trim_end_matches('/')
    );
    post_multipart_file(&url, token, file_path).await
}

pub async fn list_project_images(base_url: &str, token: &str, project: &str) -> Result<Value> {
    let url = format!(
        "{}/api/v1/projects/{project}/images",
        base_url.trim_end_matches('/')
    );
    fetch_authenticated(&url, token).await
}

pub async fn download_project_image(
    base_url: &str,
    token: &str,
    project: &str,
    id: &str,
    size: Option<&str>,
) -> Result<Vec<u8>> {
    let mut url = format!(
        "{}/api/v1/projects/{project}/images/{id}",
        base_url.trim_end_matches('/')
    );
    if let Some(s) = size.filter(|s| !s.is_empty()) {
        url.push_str(&format!("?size={s}"));
    }

    let resp = reqwest::Client::new()
        .get(&url)
        .bearer_auth(token)
        .send()
        .await?;
    if resp.status().is_success() {
        Ok(resp.bytes().await?.to_vec())
    } else {
        Err(response_error(resp).await)
    }
}

pub async fn delete_project_image(
    base_url: &str,
    token: &str,
    project: &str,
    id: &str,
) -> Result<()> {
    delete_scoped_object(base_url, token, project, "images", id).await
}

async fn post_multipart_file(url: &str, token: &str, file_path: &Path) -> Result<Value> {
    let bytes = std::fs::read(file_path)
        .with_context(|| format!("failed to read file {}", file_path.display()))?;
    let filename = file_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("upload.bin")
        .to_string();

    let part = Part::bytes(bytes).file_name(filename);
    let form = Form::new().part("file", part);

    let resp = reqwest::Client::new()
        .post(url)
        .bearer_auth(token)
        .multipart(form)
        .send()
        .await?;

    if resp.status().is_success() {
        Ok(resp.json::<Value>().await?)
    } else {
        Err(response_error(resp).await)
    }
}

/// Fetch event log from the debug endpoint (requires godmode).
pub async fn debug_events(base_url: &str, token: &str) -> Result<Value> {
    let url = format!("{}/api/v1/debug/events", base_url.trim_end_matches('/'));
    fetch_authenticated(&url, token).await
}

fn project_url(base_url: &str, project: &str, rest: &str) -> String {
    format!(
        "{}/api/v1/projects/{}/{}",
        base_url.trim_end_matches('/'),
        project,
        rest
    )
}

/// Steps and pipelines defined by a pipeline's script.
pub async fn pipeline_entries(
    base_url: &str,
    token: &str,
    project: &str,
    id: &str,
    branch: Option<&str>,
) -> Result<Value> {
    let mut url = reqwest::Url::parse(&project_url(
        base_url,
        project,
        &format!("pipelines/{id}/entries"),
    ))?;
    if let Some(branch) = branch {
        url.query_pairs_mut().append_pair("branch", branch);
    }
    fetch_authenticated(url.as_str(), token).await
}

/// Start a run of `entry` (a pipeline name or a single step).
pub async fn start_pipeline_run(
    base_url: &str,
    token: &str,
    project: &str,
    id: &str,
    entry: &str,
    branch: Option<&str>,
) -> Result<Value> {
    let mut body = serde_json::json!({ "entry": entry });
    if let Some(branch) = branch {
        body["branch"] = serde_json::json!(branch);
    }
    post_authenticated(
        &project_url(base_url, project, &format!("pipelines/{id}/runs")),
        token,
        body,
    )
    .await
}

/// Decrypt one project secret: `{ id, hash_code, credential }`.
pub async fn reveal_secret(base_url: &str, token: &str, project: &str, id: &str) -> Result<Value> {
    let url = project_url(base_url, project, &format!("secrets/{id}/reveal"));
    post_authenticated(&url, token, serde_json::json!({})).await
}

pub async fn cancel_pipeline_run(
    base_url: &str,
    token: &str,
    project: &str,
    run: &str,
) -> Result<Value> {
    let url = project_url(base_url, project, &format!("pipeline_runs/{run}/cancel"));
    post_authenticated(&url, token, serde_json::json!({})).await
}

/// One slice of a shell call's log, starting at byte `offset`.
pub async fn pipeline_run_log(
    base_url: &str,
    token: &str,
    project: &str,
    run: &str,
    step: usize,
    call: usize,
    offset: usize,
) -> Result<Value> {
    let url = project_url(
        base_url,
        project,
        &format!("pipeline_runs/{run}/logs/{step}/{call}?offset={offset}"),
    );
    fetch_authenticated(&url, token).await
}

async fn post_authenticated(url: &str, token: &str, body: Value) -> Result<Value> {
    let resp = default_client()
        .post(url)
        .header("Authorization", format!("Bearer {}", token))
        .json(&body)
        .send()
        .await?;

    if resp.status().is_success() {
        Ok(resp.json::<Value>().await?)
    } else {
        Err(response_error(resp).await)
    }
}

async fn fetch_authenticated(url: &str, token: &str) -> Result<Value> {
    let resp = default_client()
        .get(url)
        .header("Authorization", format!("Bearer {}", token))
        .send()
        .await?;

    if resp.status().is_success() {
        Ok(resp.json::<Value>().await?)
    } else {
        Err(response_error(resp).await)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kind_pluralization() {
        assert_eq!(to_api_kind("group"), "groups");
        assert_eq!(to_api_kind("user"), "users");
        assert_eq!(to_api_kind("project"), "projects");
        assert_eq!(to_api_kind("membership"), "memberships");
        assert_eq!(to_api_kind("service_account"), "service_accounts");
        assert_eq!(to_api_kind("pipeline_account"), "pipeline_accounts");
        // already plural — unchanged
        assert_eq!(to_api_kind("groups"), "groups");
        assert_eq!(to_api_kind("users"), "users");
    }

    #[test]
    fn kind_singular() {
        assert_eq!(to_singular_kind("groups"), "group");
        assert_eq!(to_singular_kind("users"), "user");
        assert_eq!(to_singular_kind("memberships"), "membership");
        // already singular — unchanged
        assert_eq!(to_singular_kind("group"), "group");
    }

    #[test]
    fn scoped_kind_detection() {
        assert!(is_scoped_kind("ticketgroups"));
        assert!(is_scoped_kind("tickets"));
        assert!(is_scoped_kind("secrets"));
        assert!(is_scoped_kind("pipelines"));
        assert!(is_scoped_kind("pipeline_runs"));
        assert!(!is_scoped_kind("groups"));
        assert!(!is_scoped_kind("users"));
        assert!(!is_scoped_kind("projects"));
    }

    #[test]
    fn transient_error_classification() {
        use reqwest::StatusCode;

        for status in [
            StatusCode::INTERNAL_SERVER_ERROR,
            StatusCode::BAD_GATEWAY,
            StatusCode::SERVICE_UNAVAILABLE,
            StatusCode::GATEWAY_TIMEOUT,
            StatusCode::TOO_MANY_REQUESTS,
            StatusCode::REQUEST_TIMEOUT,
        ] {
            let err: anyhow::Error = HttpStatusError {
                status,
                message: None,
            }
            .into();
            assert!(is_transient_error(&err), "{status} should be transient");
            assert!(
                is_transient_error(&err.context("wrapped")),
                "wrapped {status} should still be transient"
            );
        }

        for status in [
            StatusCode::BAD_REQUEST,
            StatusCode::UNAUTHORIZED,
            StatusCode::FORBIDDEN,
            StatusCode::NOT_FOUND,
            StatusCode::CONFLICT,
            StatusCode::UNPROCESSABLE_ENTITY,
        ] {
            let err: anyhow::Error = HttpStatusError {
                status,
                message: Some("nope".into()),
            }
            .into();
            assert!(
                !is_transient_error(&err),
                "{status} should NOT be transient"
            );
            assert_eq!(err.to_string(), format!("nope ({status})"));
        }

        let plain = anyhow::anyhow!("schema mismatch");
        assert!(!is_transient_error(&plain));
    }
}
