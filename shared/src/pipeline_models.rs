//! Pipeline definitions and run records.
//!
//! A pipeline document (`pipelines` collection) points at JavaScript source: inline, or a
//! file in one of the project's repositories. A run (`pipeline_runs`) executes one named
//! entry of that source. The backend owns run documents; clients only read them.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

pub const DEFAULT_PIPELINE_PATH: &str = "pipelines.js";

fn default_path() -> String {
    DEFAULT_PIPELINE_PATH.to_string()
}

/// Where a pipeline's JavaScript comes from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum PipelineSource {
    Inline {
        script: String,
    },
    Repo {
        /// URL or `name` of a project repository. Defaults to the first repository.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        repository: Option<String>,
        #[serde(default = "default_path")]
        path: String,
        /// Branch to read the file from. Defaults to the run's branch, then the
        /// repository's `default_branch`, then the remote HEAD.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        branch: Option<String>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum RunStatus {
    #[default]
    Queued,
    Running,
    Succeeded,
    Failed,
    Canceled,
    /// A step that never ran because an earlier step failed or the run was canceled.
    Skipped,
}

impl RunStatus {
    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Succeeded | Self::Failed | Self::Canceled | Self::Skipped)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Running => "running",
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
            Self::Canceled => "canceled",
            Self::Skipped => "skipped",
        }
    }
}

/// The script a run executed, recorded when the run starts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunSource {
    /// `inline` or `repo`.
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repository: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    pub script_sha256: String,
}

/// A branch resolved to a commit. Every checkout of the same repository and branch in
/// one run uses this commit, so all steps build the same code.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolvedCommit {
    pub repository: String,
    pub branch: String,
    pub sha: String,
    #[serde(default)]
    pub message: String,
}

/// One shell call (`run` or `bash`) made by a step.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunCall {
    pub index: u32,
    /// `run` or `bash`.
    pub function: String,
    pub capability: String,
    /// The command as written in the script, without the checkout prelude.
    pub command: String,
    pub status: RunStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub omq_cap: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub omq_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i64>,
    #[serde(default)]
    pub timed_out: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunStep {
    pub name: String,
    pub status: RunStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default)]
    pub calls: Vec<RunCall>,
}

/// External view of a `pipeline_runs` document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PipelineRun {
    pub id: String,
    pub project: String,
    pub pipeline: String,
    pub entry: String,
    pub status: RunStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    pub triggered_by: String,
    pub created_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<RunSource>,
    #[serde(default)]
    pub commits: BTreeMap<String, ResolvedCommit>,
    #[serde(default)]
    pub steps: Vec<RunStep>,
}

/// Response of `GET …/pipelines/{id}/entries`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PipelineEntries {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<ResolvedCommit>,
    pub steps: Vec<String>,
    pub pipelines: BTreeMap<String, Vec<String>>,
}

/// Response of `GET …/pipeline_runs/{id}/logs/{step}/{call}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunLogChunk {
    pub log: String,
    pub next_offset: usize,
    pub done: bool,
}
