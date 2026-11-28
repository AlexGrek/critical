//! `cr1t pipelines …` and `cr1t runs …`: discover entries, start runs, follow logs, cancel.
//!
//! Plain CRUD (list/get/describe/delete, `apply`) goes through the generic scoped helpers.

use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::time::Duration;

use anyhow::{Result, bail};
use crit_shared::pipeline_models::{PipelineEntries, PipelineRun, RunLogChunk, RunStatus};

use crate::{OutputFormat, api, context};

const FOLLOW_POLL: Duration = Duration::from_millis(1000);

pub async fn entries(project: &str, id: &str, branch: Option<&str>, fmt: OutputFormat) -> Result<()> {
    let ctx = context::require_current()?;
    let value = api::pipeline_entries(&ctx.url, &ctx.token, project, id, branch).await?;
    match fmt {
        OutputFormat::Json => println!("{}", serde_json::to_string_pretty(&value)?),
        OutputFormat::Yaml => print!("{}", serde_yaml::to_string(&value)?),
        OutputFormat::Table => {
            let entries: PipelineEntries = serde_json::from_value(value)?;
            if let Some(commit) = &entries.commit {
                println!("source: {} @ {} ({})", commit.repository, commit.branch, short(&commit.sha));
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
pub async fn run(project: &str, id: &str, entry: &str, branch: Option<&str>, follow: bool) -> Result<()> {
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
    let mut offsets: HashMap<(usize, usize), usize> = HashMap::new();
    let mut finished: HashMap<(usize, usize), bool> = HashMap::new();
    let mut announced_steps = 0;
    let mut reported_steps: HashSet<usize> = HashSet::new();
    loop {
        let value = api::get_scoped_kind(&ctx.url, &ctx.token, project, "pipeline_runs", run_id).await?;
        let run: PipelineRun = serde_json::from_value(value)?;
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
                    eprintln!("--> {}({:?}) on {}", call.function, call.command, call.capability);
                    offsets.insert(key, 0);
                }
                loop {
                    let offset = offsets[&key];
                    let chunk: RunLogChunk = serde_json::from_value(
                        api::pipeline_run_log(&ctx.url, &ctx.token, project, run_id, si, ci, offset).await?,
                    )?;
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
        tokio::time::sleep(FOLLOW_POLL).await;
    }
}

fn short(sha: &str) -> &str {
    sha.get(..12).unwrap_or(sha)
}
