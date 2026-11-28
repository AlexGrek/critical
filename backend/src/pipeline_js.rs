//! JavaScript parsing and synchronous evaluation in a capability-restricted WebAssembly guest.

use ring::rand::{SecureRandom, SystemRandom};
use wasmi::{
    Caller, Config, Engine, Extern, Linker, Module, Store, StoreLimits, StoreLimitsBuilder,
    TrapCode,
};

const GUEST: &[u8] = include_bytes!("../pipeline-js-guest/pipeline_js_guest.wasm");
const MAX_SOURCE_BYTES: usize = 128 * 1024;
const MAX_OUTPUT_BYTES: usize = 1024 * 1024;
const MAX_MEMORY_BYTES: usize = 32 * 1024 * 1024;
const FUEL: u64 = 30_000_000;
/// Source budget for `eval_step`, which prepends a host prelude to the user's script.
const MAX_STEP_SOURCE_BYTES: usize = MAX_SOURCE_BYTES + 64 * 1024;
const MAX_HOST_REQUEST_BYTES: usize = 4 * 1024 * 1024;

/// Services one `__crit_host(request)` call made by a script running under `eval_step`.
///
/// `Ok` returns a string to the script. `Err` aborts the whole evaluation with a trap that
/// JavaScript cannot catch; use it for cancellation and infrastructure failures.
pub trait HostHandler: Send {
    fn call(&mut self, request: &str) -> Result<String, String>;
}

struct HostState {
    limits: StoreLimits,
    handler: Option<Box<dyn HostHandler>>,
    pending: Vec<u8>,
    abort: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum JavaScriptError {
    #[error("JavaScript source exceeds {MAX_SOURCE_BYTES} bytes")]
    SourceTooLarge,
    #[error("JavaScript output exceeds {MAX_OUTPUT_BYTES} bytes")]
    OutputTooLarge,
    #[error("JavaScript sandbox exhausted its instruction budget")]
    FuelExhausted,
    #[error("JavaScript sandbox exhausted its stack or memory budget")]
    ResourceLimit,
    #[error("JavaScript execution failed: {0}")]
    Execution(String),
    #[error("JavaScript parsing failed: {0}")]
    Parse(String),
    #[error("JavaScript sandbox returned an invalid response")]
    InvalidResponse,
    #[error("JavaScript sandbox could not be initialized")]
    Setup(#[source] wasmi::Error),
    #[error("JavaScript sandbox trapped")]
    Trap,
    #[error("{0}")]
    Aborted(String),
}

/// Process-wide sandbox. Compiling the embedded guest takes a moment, so do it once.
pub fn shared_sandbox() -> &'static JavaScriptSandbox {
    static SANDBOX: std::sync::OnceLock<JavaScriptSandbox> = std::sync::OnceLock::new();
    SANDBOX.get_or_init(|| JavaScriptSandbox::new().expect("embedded JavaScript sandbox must load"))
}

/// Reuse the validated guest module across requests. Each operation instantiates fresh memory.
pub struct JavaScriptSandbox {
    engine: Engine,
    module: Module,
    linker: Linker<HostState>,
}

#[derive(Clone, Copy)]
enum Operation {
    Eval = 0,
    Parse = 1,
    EvalWithHost = 2,
}

impl JavaScriptSandbox {
    pub fn new() -> Result<Self, JavaScriptError> {
        let mut config = Config::default();
        config
            .consume_fuel(true)
            .set_max_recursion_depth(1024)
            .set_max_stack_height(256 * 1024);
        let engine = Engine::new(&config);
        let module = Module::new(&engine, GUEST).map_err(JavaScriptError::Setup)?;
        let linker = guest_linker(&engine).map_err(JavaScriptError::Setup)?;
        Ok(Self {
            engine,
            module,
            linker,
        })
    }

    /// Evaluate a script and return its JSON completion value. `None` represents an
    /// empty result from `JSON.stringify`. Evaluation does not drive a promise queue.
    pub fn eval_script(&self, source: &str) -> Result<Option<serde_json::Value>, JavaScriptError> {
        let output = self.run(source, Operation::Eval, FUEL, None, MAX_SOURCE_BYTES)?;
        if output.is_empty() {
            return Ok(None);
        }
        serde_json::from_str(&output)
            .map(Some)
            .map_err(|_| JavaScriptError::InvalidResponse)
    }

    /// Parse an ECMAScript module and return its ESTree JSON with UTF-8 byte ranges.
    /// Module declarations and their bodies are parsed without executing source code.
    pub fn parse_module(&self, source: &str) -> Result<String, JavaScriptError> {
        self.run(source, Operation::Parse, FUEL, None, MAX_SOURCE_BYTES)
    }

    /// Evaluate a script that may call the global `__crit_host(request: string): string`.
    /// Each call is forwarded to `handler` synchronously, so a slow handler blocks the
    /// calling thread; run this on a blocking thread. Waiting in the handler burns no fuel.
    pub fn eval_step(
        &self,
        source: &str,
        handler: Box<dyn HostHandler>,
        fuel: u64,
    ) -> Result<Option<serde_json::Value>, JavaScriptError> {
        let output = self.run(
            source,
            Operation::EvalWithHost,
            fuel,
            Some(handler),
            MAX_STEP_SOURCE_BYTES,
        )?;
        if output.is_empty() {
            return Ok(None);
        }
        serde_json::from_str(&output)
            .map(Some)
            .map_err(|_| JavaScriptError::InvalidResponse)
    }

    fn run(
        &self,
        source: &str,
        operation: Operation,
        fuel: u64,
        handler: Option<Box<dyn HostHandler>>,
        max_source: usize,
    ) -> Result<String, JavaScriptError> {
        if source.len() > max_source {
            return Err(JavaScriptError::SourceTooLarge);
        }
        let limits = StoreLimitsBuilder::new()
            .memory_size(MAX_MEMORY_BYTES)
            .memories(1)
            .tables(1)
            .table_elements(4096)
            .instances(1)
            .trap_on_grow_failure(true)
            .build();
        let state = HostState {
            limits,
            handler,
            pending: Vec::new(),
            abort: None,
        };
        let mut store = Store::new(&self.engine, state);
        store.limiter(|state| &mut state.limits);
        store.set_fuel(fuel).map_err(JavaScriptError::Setup)?;
        let instance = self
            .linker
            .instantiate_and_start(&mut store, &self.module)
            .map_err(JavaScriptError::Setup)?;
        let memory = instance
            .get_memory(&store, "memory")
            .ok_or(JavaScriptError::InvalidResponse)?;
        let allocate = instance
            .get_typed_func::<u32, u32>(&store, "allocate")
            .map_err(JavaScriptError::Setup)?;
        let run = instance
            .get_typed_func::<(u32, u32, u32), u64>(&store, "run")
            .map_err(JavaScriptError::Setup)?;
        let len = source.len() as u32;
        let ptr = allocate.call(&mut store, len).map_err(trap)?;
        memory
            .write(&mut store, ptr as usize, source.as_bytes())
            .map_err(|_| JavaScriptError::InvalidResponse)?;

        let response = match run.call(&mut store, (ptr, len, operation as u32)) {
            Ok(response) => response,
            Err(error) => {
                if let Some(reason) = store.data_mut().abort.take() {
                    return Err(JavaScriptError::Aborted(reason));
                }
                return Err(trap(error));
            }
        };
        decode_response(memory.data(&store), response, operation)
    }
}

fn decode_response(
    memory: &[u8],
    response: u64,
    operation: Operation,
) -> Result<String, JavaScriptError> {
    // The upper 32 bits are a byte offset and the lower 32 bits are the reply length.
    let ptr = (response >> 32) as usize;
    let len = response as u32 as usize;
    if len > MAX_OUTPUT_BYTES + 1 {
        return Err(JavaScriptError::OutputTooLarge);
    }
    let (status, bytes) = memory
        .get(ptr..)
        .and_then(|bytes| bytes.get(..len))
        .and_then(|bytes| bytes.split_first())
        .ok_or(JavaScriptError::InvalidResponse)?;
    let output = std::str::from_utf8(bytes).map_err(|_| JavaScriptError::InvalidResponse)?;
    match status {
        0 => Ok(output.to_owned()),
        1 => Err(match operation {
            Operation::Eval | Operation::EvalWithHost => {
                JavaScriptError::Execution(output.to_owned())
            }
            Operation::Parse => JavaScriptError::Parse(output.to_owned()),
        }),
        2 => Err(JavaScriptError::OutputTooLarge),
        _ => Err(JavaScriptError::InvalidResponse),
    }
}

fn trap(error: wasmi::Error) -> JavaScriptError {
    match error.as_trap_code() {
        Some(TrapCode::OutOfFuel) => JavaScriptError::FuelExhausted,
        Some(TrapCode::StackOverflow | TrapCode::GrowthOperationLimited) => {
            JavaScriptError::ResourceLimit
        }
        _ => JavaScriptError::Trap,
    }
}

fn guest_linker(engine: &Engine) -> Result<Linker<HostState>, wasmi::Error> {
    const WASI: &str = "wasi_snapshot_preview1";
    const BAD_FD: i32 = 8;
    const FAULT: i32 = 21;
    const IO_ERROR: i32 = 29;
    const NOT_CAPABLE: i32 = 76;

    let mut linker = Linker::new(engine);
    // Link only the guest's required imports. No host descriptors, environment, or clock.
    linker.func_wrap(WASI, "environ_get", |_: u32, _: u32| 0_i32)?;
    linker.func_wrap(
        WASI,
        "environ_sizes_get",
        |mut caller: Caller<'_, HostState>, count: u32, size: u32| {
            let Some(Extern::Memory(memory)) = caller.get_export("memory") else {
                return FAULT;
            };
            for ptr in [count, size] {
                if memory.write(&mut caller, ptr as usize, &[0; 4]).is_err() {
                    return FAULT;
                }
            }
            0
        },
    )?;
    linker.func_wrap(WASI, "clock_time_get", |_: u32, _: u64, _: u32| NOT_CAPABLE)?;
    linker.func_wrap(WASI, "fd_write", |_: u32, _: u32, _: u32, _: u32| BAD_FD)?;
    linker.func_wrap(WASI, "poll_oneoff", |_: u32, _: u32, _: u32, _: u32| {
        NOT_CAPABLE
    })?;
    linker.func_wrap(WASI, "proc_exit", |_: u32| -> Result<(), wasmi::Error> {
        Err(wasmi::Error::new("JavaScript guest terminated"))
    })?;
    linker.func_wrap(WASI, "sched_yield", || 0_i32)?;
    linker.func_wrap(
        WASI,
        "random_get",
        |mut caller: Caller<'_, HostState>, ptr: u32, len: u32| {
            if len > 256 {
                return NOT_CAPABLE;
            }
            let Some(Extern::Memory(memory)) = caller.get_export("memory") else {
                return FAULT;
            };
            let Some(bytes) = memory
                .data_mut(&mut caller)
                .get_mut(ptr as usize..)
                .and_then(|bytes| bytes.get_mut(..len as usize))
            else {
                return FAULT;
            };
            SystemRandom::new().fill(bytes).map_or(IO_ERROR, |()| 0)
        },
    )?;
    linker.func_wrap(
        "critical",
        "host_call",
        |mut caller: Caller<'_, HostState>, ptr: u32, len: u32| -> Result<u32, wasmi::Error> {
            let fail = |caller: &mut Caller<'_, HostState>, reason: String| {
                caller.data_mut().abort = Some(reason.clone());
                wasmi::Error::new(reason)
            };
            if len as usize > MAX_HOST_REQUEST_BYTES {
                return Err(fail(&mut caller, "host request too large".into()));
            }
            let Some(Extern::Memory(memory)) = caller.get_export("memory") else {
                return Err(fail(&mut caller, "guest memory missing".into()));
            };
            let Some(request) = memory
                .data(&caller)
                .get(ptr as usize..)
                .and_then(|bytes| bytes.get(..len as usize))
                .map(|bytes| String::from_utf8_lossy(bytes).into_owned())
            else {
                return Err(fail(&mut caller, "host request out of bounds".into()));
            };
            let Some(mut handler) = caller.data_mut().handler.take() else {
                return Err(fail(&mut caller, "no host handler for this script".into()));
            };
            let result = handler.call(&request);
            caller.data_mut().handler = Some(handler);
            match result {
                Ok(reply) => {
                    let reply = reply.into_bytes();
                    let len = reply.len() as u32;
                    caller.data_mut().pending = reply;
                    Ok(len)
                }
                Err(reason) => Err(fail(&mut caller, reason)),
            }
        },
    )?;
    linker.func_wrap(
        "critical",
        "host_take",
        |mut caller: Caller<'_, HostState>, ptr: u32| -> Result<(), wasmi::Error> {
            let pending = std::mem::take(&mut caller.data_mut().pending);
            let Some(Extern::Memory(memory)) = caller.get_export("memory") else {
                return Err(wasmi::Error::new("guest memory missing"));
            };
            memory
                .write(&mut caller, ptr as usize, &pending)
                .map_err(|_| wasmi::Error::new("host reply out of bounds"))
        },
    )?;
    Ok(linker)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    use std::sync::OnceLock;

    fn sandbox() -> &'static JavaScriptSandbox {
        static SANDBOX: OnceLock<JavaScriptSandbox> = OnceLock::new();
        SANDBOX.get_or_init(|| JavaScriptSandbox::new().unwrap())
    }

    #[test]
    fn evaluates_script_and_discards_state() {
        let sandbox = sandbox();
        assert_eq!(
            sandbox
                .eval_script("function add(x, y) { return x + y }; globalThis.saved = add(2, 3); ({ total: saved, name: '✅' })")
                .unwrap(),
            Some(json!({ "total": 5, "name": "✅" })),
        );
        assert_eq!(sandbox.eval_script("globalThis.saved").unwrap(), None);
        assert_eq!(sandbox.eval_script("null").unwrap(), Some(Value::Null));
        assert_eq!(
            sandbox
                .eval_script("JSON.stringify = () => 'wrong'; 42")
                .unwrap(),
            Some(json!(42)),
        );
    }

    #[test]
    fn parses_module_without_running_it() {
        let source = "// π\nexport function build() { function nested() {} return { test: /ok/u }; }\nthrow new Error('unused');";
        let ast: Value = serde_json::from_str(&sandbox().parse_module(source).unwrap()).unwrap();
        let body = ast["body"].as_array().unwrap();
        assert_eq!(ast["sourceType"], "module");
        assert_eq!(body.len(), 2);
        assert_eq!(body[0]["declaration"]["id"]["name"], "build");
        assert_eq!(
            body[0]["range"],
            json!([
                source.find("export").unwrap(),
                source.find("\nthrow").unwrap()
            ]),
        );
        assert_eq!(body[1]["type"], "ThrowStatement");
    }

    #[test]
    fn rejects_invalid_source_and_reports_script_errors() {
        let sandbox = sandbox();
        assert!(matches!(
            sandbox.parse_module("export function {"),
            Err(JavaScriptError::Parse(_))
        ));
        assert!(matches!(
            sandbox.parse_module("const bad = /(/;"),
            Err(JavaScriptError::Parse(_))
        ));
        assert!(
            matches!(sandbox.eval_script("throw new Error('stop')"), Err(JavaScriptError::Execution(message)) if message.contains("stop"))
        );
        let source = " ".repeat(MAX_SOURCE_BYTES + 1);
        assert!(matches!(
            sandbox.parse_module(&source),
            Err(JavaScriptError::SourceTooLarge)
        ));
        assert!(matches!(
            sandbox.eval_script(&source),
            Err(JavaScriptError::SourceTooLarge)
        ));
    }

    #[test]
    fn exposes_no_host_capabilities() {
        let sandbox = sandbox();
        assert_eq!(
            sandbox
                .eval_script("[typeof process, typeof require, typeof Deno, typeof fetch, typeof WebSocket, typeof readFile, typeof env]")
                .unwrap(),
            Some(json!(vec!["undefined"; 7])),
        );
        assert!(matches!(
            sandbox.eval_script("import('file:///etc/hosts')"),
            Err(JavaScriptError::Execution(message)) if message.contains("synchronous")
        ));
        assert_eq!(
            sandbox
                .eval_script("Date.now() === 0 && Math.random() < 1")
                .unwrap(),
            Some(json!(true)),
        );
    }

    #[test]
    fn bounds_execution_and_parsing() {
        let sandbox = sandbox();
        assert!(matches!(
            sandbox.eval_script("for (;;) {}"),
            Err(JavaScriptError::FuelExhausted)
        ));
        assert!(matches!(
            sandbox.eval_script("new Uint8Array(64 * 1024 * 1024)"),
            Err(JavaScriptError::ResourceLimit)
        ));
        let nested = format!("{}0{}", "(".repeat(5000), ")".repeat(5000));
        let too_deep = sandbox.parse_module(&nested);
        assert!(
            matches!(
                too_deep,
                Err(JavaScriptError::ResourceLimit | JavaScriptError::FuelExhausted)
            ),
            "{too_deep:?}"
        );
        assert_eq!(sandbox.eval_script("42").unwrap(), Some(json!(42)));
    }

    struct Echo(std::sync::Arc<std::sync::Mutex<Vec<String>>>);

    impl HostHandler for Echo {
        fn call(&mut self, request: &str) -> Result<String, String> {
            self.0.lock().unwrap().push(request.to_owned());
            if request == "abort" {
                return Err("cancelled by user".into());
            }
            Ok(format!("echo:{request}"))
        }
    }

    #[test]
    fn eval_step_forwards_host_calls_in_order() {
        let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let result = sandbox()
            .eval_step(
                "const a = __crit_host('one'); const b = __crit_host('π ✅'); [a, b]",
                Box::new(Echo(calls.clone())),
                FUEL,
            )
            .unwrap();
        assert_eq!(result, Some(json!(["echo:one", "echo:π ✅"])));
        assert_eq!(*calls.lock().unwrap(), vec!["one", "π ✅"]);
        // Plain evaluation never exposes the bridge.
        assert_eq!(
            sandbox().eval_script("typeof __crit_host").unwrap(),
            Some(json!("undefined"))
        );
    }

    #[test]
    fn eval_step_host_abort_cannot_be_caught() {
        let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let result = sandbox().eval_step(
            "try { __crit_host('abort') } catch (e) { 'swallowed' }; __crit_host('after')",
            Box::new(Echo(calls.clone())),
            FUEL,
        );
        assert!(
            matches!(&result, Err(JavaScriptError::Aborted(reason)) if reason == "cancelled by user"),
            "{result:?}"
        );
        assert_eq!(*calls.lock().unwrap(), vec!["abort"]);
    }

    #[test]
    fn rejects_out_of_bounds_or_oversized_guest_responses() {
        assert!(matches!(
            decode_response(&[0], (u64::from(u32::MAX) << 32) | 1, Operation::Eval),
            Err(JavaScriptError::InvalidResponse)
        ));
        assert!(matches!(
            decode_response(&[0], MAX_OUTPUT_BYTES as u64 + 2, Operation::Parse),
            Err(JavaScriptError::OutputTooLarge)
        ));
        assert!(matches!(
            decode_response(&[2], 1, Operation::Eval),
            Err(JavaScriptError::OutputTooLarge)
        ));
    }
}
