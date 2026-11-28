//! Pipeline engine: JavaScript-defined pipelines executed as OffloadMQ `shell.*` tasks.
//!
//! See `docs/pipeline-javascript.md` for the language and `docs/offloadmq-shell-jobs.md`
//! for the execution backend.

pub mod checkout;
pub mod discover;
pub mod host;
pub mod runner;

use std::time::Duration;

pub use runner::{PipelineEngine, ResolvedSource};

/// Host prelude defining `run`, `bash`, `checkout`, `env`, `require_cred` and `upload`.
pub const PRELUDE: &str = include_str!("prelude.js");

/// Fuel for one step. Waiting on OffloadMQ burns none; this bounds the script's own work.
pub const STEP_FUEL: u64 = 300_000_000;

#[derive(Debug, Clone)]
pub struct PipelineSettings {
    pub max_concurrent_runs: usize,
    /// Default `runtimeSecs` for a shell call.
    pub shell_timeout_secs: u64,
    /// `maxWaitSecs`: fail a shell call no agent picks up within this window.
    pub max_wait_secs: u64,
    pub poll_interval: Duration,
    pub step_fuel: u64,
}

impl Default for PipelineSettings {
    fn default() -> Self {
        Self {
            max_concurrent_runs: 4,
            shell_timeout_secs: 1800,
            max_wait_secs: 600,
            poll_interval: Duration::from_secs(2),
            step_fuel: STEP_FUEL,
        }
    }
}

const SCRIPT_PREFIX_TAIL: &str = "\n;\n";

/// The source evaluated for one step: prelude, the user's script, then the step call.
pub fn step_source(script: &str, step: &str) -> String {
    let name = serde_json::to_string(step).expect("strings serialize");
    format!("{PRELUDE}{SCRIPT_PREFIX_TAIL}{script}\n;\n__crit_run_step({name});\n")
}

/// Rewrite an uncaught error from [`step_source`] in terms of the user's script.
///
/// Boa reports positions as `(unknown at :LINE:COL)` in the combined source. Positions
/// inside the script become `(line L, col C)`; stack frames in the prelude or the step
/// trailer are dropped, since they only show Critical's own wrapper code.
pub fn script_error(script: &str, message: &str) -> String {
    let first = PRELUDE.matches('\n').count() + SCRIPT_PREFIX_TAIL.matches('\n').count() + 1;
    let last = first + script.matches('\n').count();
    let map = |line: usize| (first..=last).contains(&line).then(|| line - first + 1);

    let mut out: Vec<String> = Vec::new();
    for (i, text) in message.lines().enumerate() {
        let Some((head, line, col)) = split_position(text) else {
            out.push(text.to_string());
            continue;
        };
        let is_frame = i > 0 && head.trim_start().starts_with("at ");
        match map(line) {
            Some(line) => out.push(format!("{head} (line {line}, col {col})")),
            None if is_frame => {}
            None => out.push(head.to_string()),
        }
    }
    out.join("\n")
}

/// Split `text (unknown at :L:C)` into `(text, L, C)`.
fn split_position(text: &str) -> Option<(&str, usize, usize)> {
    let rest = text.strip_suffix(')')?;
    let start = rest.rfind(" (unknown at :")?;
    let (line, col) = rest[start + " (unknown at :".len()..].split_once(':')?;
    Some((&text[..start], line.parse().ok()?, col.parse().ok()?))
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use serde_json::{Value, json};

    use super::*;
    use crate::pipeline_js::{HostHandler, JavaScriptError, shared_sandbox};

    /// Answers like the real host: `shell` exits with the code in `exit:N` (default 0)
    /// and echoes `echo X` to stdout.
    #[derive(Clone, Default)]
    struct FakeHost {
        requests: Arc<Mutex<Vec<Value>>>,
    }

    impl HostHandler for FakeHost {
        fn call(&mut self, request: &str) -> Result<String, String> {
            let request: Value = serde_json::from_str(request).unwrap();
            self.requests.lock().unwrap().push(request.clone());
            let args = &request["args"];
            let reply = match request["op"].as_str().unwrap() {
                "shell" => {
                    let command = args["command"].as_str().unwrap();
                    if command == "abort" {
                        return Err("pipeline run was canceled".into());
                    }
                    let exit = command.strip_prefix("exit:").map_or(0, |n| n.parse::<i64>().unwrap());
                    let stdout = command.strip_prefix("echo ").unwrap_or_default();
                    json!({ "value": { "exitCode": exit, "stdout": stdout, "stderr": "boom", "timedOut": false, "error": null } })
                }
                "checkout" => json!({ "value": {
                    "script": "git fetch\n",
                    "vars": { "GIT_BRANCH": "main", "GIT_COMMIT": "abc", "GIT_COMMIT_MESSAGE": "msg", "REPOSITORY_URL": "https://x/r.git" },
                }}),
                "require_cred" if args["name"] == "TOKEN" => json!({ "value": null }),
                "require_cred" => json!({ "error": format!("required credential {} is not defined", args["name"].as_str().unwrap()) }),
                op => panic!("unexpected op {op}"),
            };
            Ok(reply.to_string())
        }
    }

    fn run_step(script: &str, step: &str) -> (Result<Option<Value>, JavaScriptError>, Vec<Value>) {
        let host = FakeHost::default();
        let result = shared_sandbox().eval_step(&step_source(script, step), Box::new(host.clone()), STEP_FUEL);
        let requests = host.requests.lock().unwrap().clone();
        (result, requests)
    }

    fn shells(requests: &[Value]) -> Vec<&Value> {
        requests.iter().filter(|r| r["op"] == "shell").map(|r| &r["args"]).collect()
    }

    #[test]
    fn runs_the_named_step_with_captured_output() {
        let (result, requests) = run_step(
            r#"
            function build() {
                const v = run("echo 1.2.3").stdout;
                bash("make VERSION=" + v);
            }
            function other() { run("never") }
            "#,
            "build",
        );
        result.unwrap();
        let calls = shells(&requests);
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0]["cap"], "shell.any");
        assert_eq!(calls[0]["function"], "run");
        assert_eq!(calls[1]["cap"], "shell.bash");
        assert_eq!(calls[1]["command"], "make VERSION=1.2.3");
    }

    #[test]
    fn errors_report_script_lines_without_prelude_frames() {
        let script = "function helper() {\n  run(\"exit:3\")\n}\nfunction s() {\n  helper()\n}\n";
        let (result, _) = run_step(script, "s");
        let Err(JavaScriptError::Execution(raw)) = result else { panic!("{result:?}") };
        let message = script_error(script, &raw);
        assert!(message.starts_with("Error: run(\"exit:3\") failed: exit code 3"), "{message}");
        assert!(message.contains("at helper (line 2, col"), "{message}");
        assert!(message.contains("at s (line 5, col"), "{message}");
        assert!(!message.contains("unknown at"), "{message}");
        assert!(!message.contains("<main>"), "{message}");
    }

    #[test]
    fn failed_command_throws_unless_allowed() {
        let (result, _) = run_step(r#"function s() { run("exit:3") }"#, "s");
        let Err(JavaScriptError::Execution(message)) = result else { panic!("{result:?}") };
        assert!(message.contains("exit code 3"), "{message}");
        assert!(message.contains("boom"), "{message}");

        let (result, requests) = run_step(
            r#"function s() {
                const r = run("exit:2", { allowFailure: true });
                if (r.isOk || r.exitCode !== 2) throw new Error("bad result");
                try { r.orFail(); } catch (e) { run("echo caught"); }
                if (run("echo ok").orFail().stdout !== "ok") throw new Error("orFail must return the result");
            }"#,
            "s",
        );
        result.unwrap();
        assert_eq!(shells(&requests)[1]["command"], "echo caught");
    }

    #[test]
    fn env_and_checkout_apply_to_later_calls() {
        let (result, requests) = run_step(
            r#"
            env("GLOBAL", "top");
            function s() {
                run("echo before");
                env({ A: 1, GLOBAL: null });
                const git = checkout();
                if (GIT_COMMIT !== "abc" || git.GIT_BRANCH !== "main") throw new Error("git vars");
                run("echo after", { env: { B: "x" }, timeout: 60, runner: " 01AGENT " });
            }"#,
            "s",
        );
        result.unwrap();
        let calls = shells(&requests);
        assert_eq!(calls[0]["pre"], "");
        assert_eq!(calls[0]["env"], json!({ "GLOBAL": "top" }));
        assert_eq!(calls[1]["pre"], "git fetch\n");
        assert_eq!(calls[1]["timeout"], 60);
        assert_eq!(calls[0]["runner"], Value::Null);
        assert_eq!(calls[1]["runner"], "01AGENT");
        assert_eq!(calls[1]["env"]["A"], "1");
        assert_eq!(calls[1]["env"]["GLOBAL"], Value::Null);
        assert_eq!(calls[1]["env"]["B"], "x");
        assert_eq!(calls[1]["env"]["GIT_COMMIT"], "abc");
        assert_eq!(calls[1]["env"]["REPOSITORY_URL"], "https://x/r.git");
    }

    #[test]
    fn guards_and_unimplemented_functions() {
        let (result, requests) = run_step("run('echo x');\nfunction s() {}", "s");
        assert!(matches!(&result, Err(JavaScriptError::Execution(m)) if m.contains("only allowed inside a pipeline step")), "{result:?}");
        assert!(shells(&requests).is_empty());

        let (result, _) = run_step("function s() { upload('x') }", "s");
        assert!(matches!(&result, Err(JavaScriptError::Execution(m)) if m.contains("not implemented")), "{result:?}");

        let (result, _) = run_step("function s() { require_cred('TOKEN'); require_cred('NOPE') }", "s");
        assert!(matches!(&result, Err(JavaScriptError::Execution(m)) if m.contains("NOPE")), "{result:?}");

        let (result, _) = run_step("function s() { if (typeof __crit_host !== 'undefined') throw new Error('leak') }", "s");
        result.unwrap();

        let (result, requests) = run_step("function s() { run('x', { runner: ' ' }) }", "s");
        assert!(matches!(&result, Err(JavaScriptError::Execution(m)) if m.contains("runner")), "{result:?}");
        assert!(shells(&requests).is_empty());

        let (result, _) = run_step("function s() { env('1BAD', 'x') }", "s");
        assert!(matches!(&result, Err(JavaScriptError::Execution(m)) if m.contains("1BAD")), "{result:?}");
    }

    #[test]
    fn host_abort_stops_the_step_even_inside_try() {
        let (result, requests) = run_step(
            r#"function s() { try { run("abort") } catch (e) {} run("echo after") }"#,
            "s",
        );
        assert!(matches!(&result, Err(JavaScriptError::Aborted(r)) if r.contains("canceled")), "{result:?}");
        assert_eq!(shells(&requests).len(), 1);
    }
}
