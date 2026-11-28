//! Minimal OffloadMQ client: submit, poll and cancel tasks.
//!
//! The wire contract is OffloadMQ's `docs/tasks-api.md` and, for `shell.*` payloads,
//! `docs/shell-api.md`. Task JSON is camelCase except `file_bucket` / `output_bucket`.

use std::fmt;

use reqwest::{Client, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Debug)]
pub enum ClientError {
    Http(reqwest::Error),
    Api { status: StatusCode, message: String },
    Serialization(serde_json::Error),
}

impl fmt::Display for ClientError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ClientError::Http(e) => write!(f, "OffloadMQ request failed: {e}"),
            ClientError::Api { status, message } => write!(f, "OffloadMQ returned {status}: {message}"),
            ClientError::Serialization(e) => write!(f, "OffloadMQ response could not be parsed: {e}"),
        }
    }
}

impl std::error::Error for ClientError {}

impl From<reqwest::Error> for ClientError {
    fn from(e: reqwest::Error) -> Self {
        ClientError::Http(e)
    }
}

impl From<serde_json::Error> for ClientError {
    fn from(e: serde_json::Error) -> Self {
        ClientError::Serialization(e)
    }
}

/// A task to submit. `fetchFiles` and `artifacts` are always sent as `[]`.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskRequest {
    pub capability: String,
    pub urgent: bool,
    pub restartable: bool,
    pub payload: Value,
    #[serde(rename = "file_bucket", skip_serializing_if = "Vec::is_empty")]
    pub file_bucket: Vec<String>,
    #[serde(rename = "output_bucket", skip_serializing_if = "Option::is_none")]
    pub output_bucket: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub runtime_secs: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timeout_secs: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_wait_secs: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, Eq, PartialEq, Hash)]
pub struct TaskId {
    pub cap: String,
    pub id: String,
}

impl fmt::Display for TaskId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}[{}]", self.cap, self.id)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum TaskStatus {
    Pending,
    Queued,
    Assigned,
    Starting,
    Running,
    Completed,
    Failed,
    CancelRequested,
    Canceled,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Deserialize)]
pub struct TaskStatusResponse {
    pub id: TaskId,
    pub status: TaskStatus,
    #[serde(default)]
    pub stage: Option<String>,
    #[serde(default)]
    pub output: Option<Value>,
    #[serde(default)]
    pub log: Option<String>,
}

impl TaskStatusResponse {
    /// `true` once the task will not change again. A cancelled running task stays
    /// `cancelRequested` until the agent reports its partial output.
    pub fn is_finished(&self) -> bool {
        match self.status {
            TaskStatus::Completed | TaskStatus::Failed | TaskStatus::Canceled => true,
            TaskStatus::CancelRequested => self.output.is_some(),
            _ => false,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
struct SubmitResponse {
    id: TaskId,
}

pub struct OffloadClient {
    base_url: String,
    api_key: String,
    http: Client,
}

impl OffloadClient {
    /// `base_url` is the server root, e.g. `https://offloadmq.example.com`.
    pub fn new(base_url: impl Into<String>, api_key: impl Into<String>) -> Self {
        Self {
            base_url: base_url.into().trim_end_matches('/').to_string(),
            api_key: api_key.into(),
            http: Client::builder()
                .timeout(std::time::Duration::from_secs(30))
                .build()
                .unwrap_or_default(),
        }
    }

    /// Submit a regular (persistent, non-urgent) task.
    pub async fn submit(&self, task: &TaskRequest) -> Result<TaskId, ClientError> {
        let mut body = serde_json::to_value(task)?;
        body["apiKey"] = json!(self.api_key);
        body["fetchFiles"] = json!([]);
        body["artifacts"] = json!([]);
        let response: SubmitResponse = self.post("/api/task/submit", &body).await?;
        Ok(response.id)
    }

    pub async fn poll(&self, id: &TaskId) -> Result<TaskStatusResponse, ClientError> {
        let path = format!("/api/task/poll/{}/{}", encode_segment(&id.cap), encode_segment(&id.id));
        self.post(&path, &json!({ "apiKey": self.api_key })).await
    }

    /// Cancel a queued or running task. A running task's process tree is killed.
    pub async fn cancel(&self, id: &TaskId) -> Result<(), ClientError> {
        let path = format!("/api/task/cancel/{}/{}", encode_segment(&id.cap), encode_segment(&id.id));
        let _: Value = self.post(&path, &json!({ "apiKey": self.api_key })).await?;
        Ok(())
    }

    async fn post<T: serde::de::DeserializeOwned>(&self, path: &str, body: &Value) -> Result<T, ClientError> {
        let response = self
            .http
            .post(format!("{}{}", self.base_url, path))
            .json(body)
            .send()
            .await?;
        let status = response.status();
        let text = response.text().await?;
        if !status.is_success() {
            return Err(ClientError::Api { status, message: truncate(&text, 500) });
        }
        if text.trim().is_empty() {
            return Ok(serde_json::from_value(Value::Null)?);
        }
        Ok(serde_json::from_str(&text)?)
    }
}

/// Percent-encode the characters OffloadMQ requires in a path segment (`/`, `:` and `%`).
fn encode_segment(segment: &str) -> String {
    segment.replace('%', "%25").replace('/', "%2F").replace(':', "%3A")
}

fn truncate(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &text[..end])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_request_uses_offloadmq_field_names() {
        let task = TaskRequest {
            capability: "shell.bash".into(),
            payload: json!({ "command": "true" }),
            runtime_secs: Some(60),
            max_wait_secs: Some(10),
            output_bucket: Some("b".into()),
            ..Default::default()
        };
        let body = serde_json::to_value(&task).unwrap();
        assert_eq!(body["runtimeSecs"], 60);
        assert_eq!(body["maxWaitSecs"], 10);
        assert_eq!(body["output_bucket"], "b");
        assert!(body.get("file_bucket").is_none());
        assert!(body.get("timeoutSecs").is_none());
    }

    #[test]
    fn cancel_requested_is_finished_only_with_output() {
        let mut status: TaskStatusResponse = serde_json::from_value(json!({
            "id": { "cap": "shell.any", "id": "1" }, "status": "cancelRequested"
        }))
        .unwrap();
        assert!(!status.is_finished());
        status.output = Some(json!({ "exit_code": -9 }));
        assert!(status.is_finished());
        let unknown: TaskStatusResponse = serde_json::from_value(json!({
            "id": { "cap": "shell.any", "id": "1" }, "status": "somethingNew"
        }))
        .unwrap();
        assert_eq!(unknown.status, TaskStatus::Unknown);
        assert!(!unknown.is_finished());
    }

    #[test]
    fn path_segments_are_encoded() {
        assert_eq!(encode_segment("llm.qwen3:8b/x"), "llm.qwen3%3A8b%2Fx");
    }
}
