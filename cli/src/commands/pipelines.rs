//! `cr1t pipelines …` and `cr1t runs …`: discover entries, start runs, follow logs, cancel.
//!
//! Plain CRUD (list/get/describe/delete, `apply`) goes through the generic scoped helpers.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::io::Write;
use std::str::FromStr;
use std::time::Duration;

use anyhow::{Result, bail};
use crit_shared::pipeline_models::{PipelineEntries, PipelineRun, RunLogChunk, RunStatus};

use crate::{OutputFormat, api, context};

const DEFAULT_FOLLOW_POLL_MS: u64 = 1000;
const DEFAULT_RETRY_INITIAL_MS: u64 = 1000;
const DEFAULT_RETRY_MAX_DELAY_MS: u64 = 5000;
const DEFAULT_MAX_RETRIES: u32 = 12;

#[derive(Clone, Copy, Debug)]
struct RetryPolicy {
    initial_delay: Duration,
    max_delay: Duration,
    max_retries: u32,
}

impl RetryPolicy {
    fn from_env() -> Self {
        Self {
            initial_delay: Duration::from_millis(env_or(
                "CR1T_FOLLOW_RETRY_INITIAL_MS",
                DEFAULT_RETRY_INITIAL_MS,
            )),
            max_delay: Duration::from_millis(env_or(
                "CR1T_FOLLOW_RETRY_MAX_DELAY_MS",
                DEFAULT_RETRY_MAX_DELAY_MS,
            )),
            max_retries: env_or("CR1T_FOLLOW_MAX_RETRIES", DEFAULT_MAX_RETRIES),
        }
    }

    fn delay_for_attempt(&self, attempt: u32) -> Duration {
        let shift = attempt.saturating_sub(1).min(10);
        let scaled = self.initial_delay.saturating_mul(1u32 << shift);
        scaled.min(self.max_delay)
    }
}

fn follow_poll_interval() -> Duration {
    Duration::from_millis(env_or("CR1T_FOLLOW_POLL_MS", DEFAULT_FOLLOW_POLL_MS))
}

fn env_or<T: FromStr>(name: &str, default: T) -> T {
    std::env::var(name)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

fn format_duration(d: Duration) -> String {
    let ms = d.as_millis();
    if ms >= 1000 && ms % 1000 == 0 {
        format!("{}s", d.as_secs())
    } else {
        format!("{ms}ms")
    }
}

async fn poll_with_retry<T, F, Fut>(follow: bool, policy: RetryPolicy, mut op: F) -> Result<T>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<T>>,
{
    let mut attempt: u32 = 0;
    loop {
        match op().await {
            Ok(val) => {
                if attempt > 0 {
                    eprintln!("  [connection restored]");
                }
                return Ok(val);
            }
            Err(err) => {
                if !follow || !api::is_transient_error(&err) {
                    return Err(err);
                }
                if attempt >= policy.max_retries {
                    return Err(anyhow::anyhow!(
                        "{err} (gave up after {} retries)",
                        policy.max_retries
                    ));
                }
                attempt += 1;
                let delay = policy.delay_for_attempt(attempt);
                eprintln!(
                    "  [network error: {err}; retrying in {} ({attempt}/{})]",
                    format_duration(delay),
                    policy.max_retries,
                );
                tokio::time::sleep(delay).await;
            }
        }
    }
}

pub async fn entries(
    project: &str,
    id: &str,
    branch: Option<&str>,
    fmt: OutputFormat,
) -> Result<()> {
    let ctx = context::require_current()?;
    let value = api::pipeline_entries(&ctx.url, &ctx.token, project, id, branch).await?;
    match fmt {
        OutputFormat::Json => println!("{}", serde_json::to_string_pretty(&value)?),
        OutputFormat::Yaml => print!("{}", serde_yaml::to_string(&value)?),
        OutputFormat::Table => {
            let entries: PipelineEntries = serde_json::from_value(value)?;
            if let Some(commit) = &entries.commit {
                println!(
                    "source: {} @ {} ({})",
                    commit.repository,
                    commit.branch,
                    short(&commit.sha)
                );
            }
            println!("PIPELINE   STEPS");
            for (name, steps) in &entries.pipelines {
                println!("{name:<10} {}", steps.join(" -> "));
            }
            println!("\nsteps (each can run alone): {}", entries.steps.join(", "));
        }
    }
    Ok(())
}

/// Start a run. Prints the run id to stdout; with `follow`, streams logs until it ends
/// and fails unless the run succeeded.
pub async fn run(
    project: &str,
    id: &str,
    entry: &str,
    branch: Option<&str>,
    follow: bool,
) -> Result<()> {
    let ctx = context::require_current()?;
    let value = api::start_pipeline_run(&ctx.url, &ctx.token, project, id, entry, branch).await?;
    let run: PipelineRun = serde_json::from_value(value)?;
    eprintln!(
        "Started run {} of {entry} ({} step{})",
        run.id,
        run.steps.len(),
        if run.steps.len() == 1 { "" } else { "s" }
    );
    if !follow {
        println!("{}", run.id);
        return Ok(());
    }
    finish(stream(project, &run.id, true).await?)
}

/// Print every log written so far; with `follow`, keep streaming until the run ends.
pub async fn logs(project: &str, run_id: &str, follow: bool) -> Result<()> {
    let run = stream(project, run_id, follow).await?;
    if follow { finish(run) } else { Ok(()) }
}

pub async fn cancel(project: &str, run_id: &str) -> Result<()> {
    let ctx = context::require_current()?;
    api::cancel_pipeline_run(&ctx.url, &ctx.token, project, run_id).await?;
    println!("pipeline_runs/{run_id} cancel requested");
    Ok(())
}

fn finish(run: PipelineRun) -> Result<()> {
    match run.status {
        RunStatus::Succeeded => {
            eprintln!("Run {} succeeded", run.id);
            Ok(())
        }
        status => bail!(
            "run {} {}{}",
            run.id,
            status.as_str(),
            run.error.map(|e| format!(": {e}")).unwrap_or_default()
        ),
    }
}

/// Walk the run's steps and calls, printing each call's log once. Logs go to stdout;
/// step and call headers go to stderr so stdout stays the raw command output.
async fn stream(project: &str, run_id: &str, follow: bool) -> Result<PipelineRun> {
    let ctx = context::require_current()?;
    let retry_policy = RetryPolicy::from_env();
    let poll_interval = follow_poll_interval();
    let mut offsets: HashMap<(usize, usize), usize> = HashMap::new();
    let mut finished: HashMap<(usize, usize), bool> = HashMap::new();
    let mut announced_steps = 0;
    let mut reported_steps: HashSet<usize> = HashSet::new();
    loop {
        let run: PipelineRun = poll_with_retry(follow, retry_policy, || async {
            let value =
                api::get_scoped_kind(&ctx.url, &ctx.token, project, "pipeline_runs", run_id)
                    .await?;
            Ok(serde_json::from_value(value)?)
        })
        .await?;
        let terminal = run.status.is_terminal();

        for (si, step) in run.steps.iter().enumerate() {
            if step.status == RunStatus::Queued || step.status == RunStatus::Skipped {
                continue;
            }
            if si >= announced_steps {
                eprintln!("==> step {} ({})", step.name, step.status.as_str());
                announced_steps = si + 1;
            }
            for (ci, call) in step.calls.iter().enumerate() {
                let key = (si, ci);
                if finished.get(&key).copied().unwrap_or(false) {
                    continue;
                }
                if !offsets.contains_key(&key) {
                    eprintln!(
                        "--> {}({:?}) on {}",
                        call.function, call.command, call.capability
                    );
                    offsets.insert(key, 0);
                }
                loop {
                    let offset = offsets[&key];
                    let chunk: RunLogChunk = poll_with_retry(follow, retry_policy, || async {
                        let value = api::pipeline_run_log(
                            &ctx.url, &ctx.token, project, run_id, si, ci, offset,
                        )
                        .await?;
                        Ok(serde_json::from_value(value)?)
                    })
                    .await?;
                    print!("{}", chunk.log);
                    std::io::stdout().flush().ok();
                    offsets.insert(key, chunk.next_offset);
                    if chunk.done {
                        if !call.status.is_terminal() {
                            // The log is complete but this run snapshot predates the call's
                            // final status; report the outcome on the next poll.
                            break;
                        }
                        finished.insert(key, true);
                        let outcome = match (&call.error, call.exit_code) {
                            (Some(error), _) => error.clone(),
                            (None, Some(code)) => format!("exit {code}"),
                            (None, None) => call.status.as_str().to_string(),
                        };
                        eprintln!("    [{outcome}]");
                        break;
                    }
                    if chunk.next_offset == offset {
                        break;
                    }
                }
            }
            if step.status.is_terminal() && reported_steps.insert(si) {
                if let Some(error) = &step.error {
                    eprintln!("==> step {} {}: {error}", step.name, step.status.as_str());
                }
            }
        }

        if terminal || !follow {
            return Ok(run);
        }
        tokio::time::sleep(poll_interval).await;
    }
}

fn short(sha: &str) -> &str {
    sha.get(..12).unwrap_or(sha)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU32, Ordering};

    use reqwest::StatusCode;

    use super::*;
    use crate::api::HttpStatusError;

    fn fast_policy(max_retries: u32) -> RetryPolicy {
        RetryPolicy {
            initial_delay: Duration::from_millis(1),
            max_delay: Duration::from_millis(5),
            max_retries,
        }
    }

    #[test]
    fn backoff_scales_and_caps() {
        let policy = RetryPolicy {
            initial_delay: Duration::from_secs(1),
            max_delay: Duration::from_secs(5),
            max_retries: 12,
        };
        assert_eq!(policy.delay_for_attempt(1), Duration::from_secs(1));
        assert_eq!(policy.delay_for_attempt(2), Duration::from_secs(2));
        assert_eq!(policy.delay_for_attempt(3), Duration::from_secs(4));
        assert_eq!(policy.delay_for_attempt(4), Duration::from_secs(5));
        assert_eq!(policy.delay_for_attempt(12), Duration::from_secs(5));
    }

    #[tokio::test]
    async fn retries_transient_errors_when_following() {
        let calls = AtomicU32::new(0);
        let res = poll_with_retry(true, fast_policy(5), || {
            let n = calls.fetch_add(1, Ordering::SeqCst);
            async move {
                if n < 3 {
                    Err(HttpStatusError {
                        status: StatusCode::BAD_GATEWAY,
                        message: None,
                    }
                    .into())
                } else {
                    Ok("recovered")
                }
            }
        })
        .await
        .unwrap();

        assert_eq!(res, "recovered");
        assert_eq!(calls.load(Ordering::SeqCst), 4);
    }

    #[tokio::test]
    async fn does_not_retry_permanent_http_errors() {
        let calls = AtomicU32::new(0);
        let err = poll_with_retry::<(), _, _>(true, fast_policy(5), || {
            calls.fetch_add(1, Ordering::SeqCst);
            async {
                Err(HttpStatusError {
                    status: StatusCode::NOT_FOUND,
                    message: Some("not found".into()),
                }
                .into())
            }
        })
        .await
        .unwrap_err();

        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert!(err.to_string().contains("not found (404 Not Found)"));
    }

    #[tokio::test]
    async fn does_not_retry_without_follow() {
        let calls = AtomicU32::new(0);
        let _err = poll_with_retry::<(), _, _>(false, fast_policy(5), || {
            calls.fetch_add(1, Ordering::SeqCst);
            async {
                Err(HttpStatusError {
                    status: StatusCode::SERVICE_UNAVAILABLE,
                    message: None,
                }
                .into())
            }
        })
        .await
        .unwrap_err();

        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn gives_up_after_max_retries() {
        let calls = AtomicU32::new(0);
        let err = poll_with_retry::<(), _, _>(true, fast_policy(3), || {
            calls.fetch_add(1, Ordering::SeqCst);
            async {
                Err(HttpStatusError {
                    status: StatusCode::GATEWAY_TIMEOUT,
                    message: None,
                }
                .into())
            }
        })
        .await
        .unwrap_err();

        // 1 initial attempt + 3 retries = 4 total calls
        assert_eq!(calls.load(Ordering::SeqCst), 4);
        assert!(err.to_string().contains("504 Gateway Timeout"));
        assert!(err.to_string().contains("gave up after 3 retries"));
    }
}
