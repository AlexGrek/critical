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

// ---------------------------------------------------------------------------
// Activity: active and recent runs plus duration estimates
// ---------------------------------------------------------------------------

/// Runs used for estimates: the newest successful runs per entry, steps per name.
pub const ESTIMATE_RUN_SAMPLES: usize = 10;
pub const ESTIMATE_STEP_SAMPLES: usize = 20;
/// Runs listed per pipeline in [`PipelineStats::last`].
pub const STATS_LAST_RUNS: usize = 10;

/// A step without its shell calls.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StepSummary {
    pub name: String,
    pub status: RunStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// A run without its script, source, commits, or shell calls.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunSummary {
    pub id: String,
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
    #[serde(default)]
    pub steps: Vec<StepSummary>,
}

/// One run in a pipeline's short history.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunMark {
    pub id: String,
    pub entry: String,
    pub status: RunStatus,
    pub created_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<DateTime<Utc>>,
}

/// Median duration of successful samples.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DurationEstimate {
    pub ms: u64,
    pub samples: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct PipelineStats {
    /// Newest first.
    pub last: Vec<RunMark>,
    /// Whole-run duration (`started_at` → `finished_at`) per entry.
    pub entries: BTreeMap<String, DurationEstimate>,
    /// Step duration per step name, across all entries of the pipeline.
    pub steps: BTreeMap<String, DurationEstimate>,
    /// Share of finished runs in `last` that succeeded; `None` when none finished.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub success_rate: Option<f64>,
}

/// Response of `GET /v1/projects/{project}/pipeline_activity`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct PipelineActivity {
    /// Queued and running runs, oldest first.
    pub active: Vec<RunSummary>,
    /// Newest first.
    pub recent: Vec<RunSummary>,
    /// Per pipeline id.
    pub pipelines: BTreeMap<String, PipelineStats>,
}

fn span_ms(start: Option<DateTime<Utc>>, end: Option<DateTime<Utc>>) -> Option<u64> {
    let ms = (end? - start?).num_milliseconds();
    u64::try_from(ms).ok()
}

fn median(mut values: Vec<u64>) -> Option<DurationEstimate> {
    if values.is_empty() {
        return None;
    }
    values.sort_unstable();
    let mid = values.len() / 2;
    let ms = if values.len() % 2 == 0 {
        (values[mid - 1] + values[mid]) / 2
    } else {
        values[mid]
    };
    Some(DurationEstimate { ms, samples: values.len() })
}

impl PipelineActivity {
    /// Build the response from `window` (newest runs first) and `active` (queued and
    /// running runs, in any order). `limit` caps `recent`.
    pub fn build(window: Vec<RunSummary>, mut active: Vec<RunSummary>, limit: usize) -> Self {
        let mut run_samples: BTreeMap<(String, String), Vec<u64>> = BTreeMap::new();
        let mut step_samples: BTreeMap<(String, String), Vec<u64>> = BTreeMap::new();
        let mut pipelines: BTreeMap<String, PipelineStats> = BTreeMap::new();

        for run in &window {
            let stats = pipelines.entry(run.pipeline.clone()).or_default();
            if stats.last.len() < STATS_LAST_RUNS {
                stats.last.push(RunMark {
                    id: run.id.clone(),
                    entry: run.entry.clone(),
                    status: run.status,
                    created_at: run.created_at,
                    started_at: run.started_at,
                    finished_at: run.finished_at,
                });
            }
            if run.status == RunStatus::Succeeded {
                let samples = run_samples.entry((run.pipeline.clone(), run.entry.clone())).or_default();
                if samples.len() < ESTIMATE_RUN_SAMPLES {
                    samples.extend(span_ms(run.started_at, run.finished_at));
                }
            }
            for step in run.steps.iter().filter(|s| s.status == RunStatus::Succeeded) {
                let samples = step_samples.entry((run.pipeline.clone(), step.name.clone())).or_default();
                if samples.len() < ESTIMATE_STEP_SAMPLES {
                    samples.extend(span_ms(step.started_at, step.finished_at));
                }
            }
        }

        for ((pipeline, entry), samples) in run_samples {
            if let (Some(stats), Some(estimate)) = (pipelines.get_mut(&pipeline), median(samples)) {
                stats.entries.insert(entry, estimate);
            }
        }
        for ((pipeline, step), samples) in step_samples {
            if let (Some(stats), Some(estimate)) = (pipelines.get_mut(&pipeline), median(samples)) {
                stats.steps.insert(step, estimate);
            }
        }
        for stats in pipelines.values_mut() {
            let finished: Vec<_> = stats.last.iter().filter(|r| r.status.is_terminal()).collect();
            if !finished.is_empty() {
                let ok = finished.iter().filter(|r| r.status == RunStatus::Succeeded).count();
                stats.success_rate = Some(ok as f64 / finished.len() as f64);
            }
        }

        active.sort_by(|a, b| a.created_at.cmp(&b.created_at).then_with(|| a.id.cmp(&b.id)));
        let recent = window.into_iter().take(limit).collect();
        Self { active, recent, pipelines }
    }
}

#[cfg(test)]
mod activity_tests {
    use super::*;
    use chrono::TimeZone;

    fn at(sec: i64) -> DateTime<Utc> {
        Utc.timestamp_opt(1_700_000_000 + sec, 0).unwrap()
    }

    fn step(name: &str, status: RunStatus, start: i64, end: Option<i64>) -> StepSummary {
        StepSummary {
            name: name.into(),
            status,
            started_at: Some(at(start)),
            finished_at: end.map(at),
            error: None,
        }
    }

    fn run(id: &str, entry: &str, status: RunStatus, start: i64, end: Option<i64>, steps: Vec<StepSummary>) -> RunSummary {
        RunSummary {
            id: id.into(),
            pipeline: "ci".into(),
            entry: entry.into(),
            status,
            branch: None,
            triggered_by: "u_a".into(),
            created_at: at(start),
            started_at: Some(at(start)),
            finished_at: end.map(at),
            error: None,
            steps,
        }
    }

    #[test]
    fn medians_runs_per_entry_and_steps_across_entries() {
        let window = vec![
            run("3", "CI", RunStatus::Failed, 200, Some(230), vec![
                step("build", RunStatus::Succeeded, 200, Some(220)),
                step("test", RunStatus::Failed, 220, Some(230)),
            ]),
            run("2", "CI", RunStatus::Succeeded, 100, Some(160), vec![
                step("build", RunStatus::Succeeded, 100, Some(130)),
                step("test", RunStatus::Succeeded, 130, Some(160)),
            ]),
            run("1", "CI", RunStatus::Succeeded, 0, Some(40), vec![
                step("build", RunStatus::Succeeded, 0, Some(10)),
                step("test", RunStatus::Succeeded, 10, Some(40)),
            ]),
            run("0", "build", RunStatus::Succeeded, -100, Some(-60), vec![
                step("build", RunStatus::Succeeded, -100, Some(-60)),
            ]),
        ];
        let activity = PipelineActivity::build(window, vec![], 2);
        let stats = &activity.pipelines["ci"];
        assert_eq!(stats.entries["CI"], DurationEstimate { ms: 50_000, samples: 2 });
        assert_eq!(stats.entries["build"], DurationEstimate { ms: 40_000, samples: 1 });
        // build: 20, 30, 10, 40 → median of 4 = (20 + 30) / 2
        assert_eq!(stats.steps["build"], DurationEstimate { ms: 25_000, samples: 4 });
        assert_eq!(stats.steps["test"], DurationEstimate { ms: 30_000, samples: 2 });
        assert_eq!(stats.success_rate, Some(0.75));
        assert_eq!(stats.last.len(), 4);
        assert_eq!(activity.recent.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), ["3", "2"]);
    }

    #[test]
    fn active_runs_oldest_first_and_unfinished_runs_have_no_rate() {
        let a = run("a", "CI", RunStatus::Running, 50, None, vec![step("build", RunStatus::Running, 50, None)]);
        let b = run("b", "CI", RunStatus::Queued, 10, None, vec![]);
        let activity = PipelineActivity::build(vec![a.clone(), b.clone()], vec![a, b], 25);
        assert_eq!(activity.active.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), ["b", "a"]);
        let stats = &activity.pipelines["ci"];
        assert!(stats.entries.is_empty() && stats.steps.is_empty());
        assert_eq!(stats.success_rate, None);
    }
}
