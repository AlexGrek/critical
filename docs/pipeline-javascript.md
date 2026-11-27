# Pipeline JavaScript

The Rust backend exposes `axum_api::pipeline_js::JavaScriptSandbox` for parsing JavaScript modules and evaluating scripts. This is the foundation for defining pipelines as functions in `pipelines.js`. Pipeline step extraction, scheduling, and OffloadMQ dispatch are deferred. [Rust implementation](../backend/src/pipeline_js.rs)

## Parse a module

`parse_module` takes UTF-8 JavaScript source and returns ESTree JSON. It parses declarations and function bodies without executing them. The top-level `Program.body` array lists statements and declarations in source order. A node’s `range` gives the start and end as UTF-8 byte offsets into the original source. The start is inclusive and the end is exclusive.

```rust
use axum_api::pipeline_js::JavaScriptSandbox;
use serde_json::Value;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let sandbox = JavaScriptSandbox::new()?;
    let source = "// Build π\nexport function build() { return { version: 1 }; }";
    let ast: Value = serde_json::from_str(&sandbox.parse_module(source)?)?;
    let export = &ast["body"][0];

    assert_eq!(export["type"], "ExportNamedDeclaration");
    assert_eq!(export["declaration"]["id"]["name"], "build");
    let start = export["range"][0].as_u64().unwrap() as usize;
    let end = export["range"][1].as_u64().unwrap() as usize;
    assert_eq!(&source[start..end], "export function build() { return { version: 1 }; }");
    Ok(())
}
```

## Evaluate a script

`eval_script` executes an ECMAScript script synchronously. The result is the script’s completion value encoded through `JSON.stringify`. A JavaScript `null` returns `Some(Value::Null)`, and an `undefined` completion returns `None`. The runtime rejects a promise returned as the completion value and leaves queued promise jobs unprocessed.

```rust
use axum_api::pipeline_js::JavaScriptSandbox;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let sandbox = JavaScriptSandbox::new()?;
    let result = sandbox.eval_script(
        "function build(version) { return { version }; } build('1.2.3');",
    )?;

    assert_eq!(result.unwrap()["version"], "1.2.3");
    Ok(())
}
```

## Isolation and limits

Wasmi runs both Boa, the JavaScript interpreter, and Oxc, the module parser, inside WebAssembly. The Rust sandbox reuses the validated Wasm module and creates a fresh instance for each operation. Guest memory and JavaScript globals are discarded when the call returns.

The guest has an empty environment and a fixed clock. Its host bindings supply bounded random bytes without exposing files, sockets, subprocesses, or module loading. Parsing an `import` declaration records it in the syntax tree without resolving it.

| Limit | Per operation |
| --- | --- |
| Source | 128 KiB of UTF-8 |
| Response payload | 1 MiB |
| WebAssembly linear memory | 32 MiB |
| Wasmi instruction budget | 30 million fuel units |
| Wasmi value stack and call depth | 256 KiB and 1,024 frames |

`JavaScriptError::Parse` carries the parser diagnostic. `Execution` carries an evaluation or result-serialization error. `SourceTooLarge`, `OutputTooLarge`, `FuelExhausted`, and `ResourceLimit` report the limit that stopped the operation first. Fuel measures work performed by the WebAssembly interpreter.

## Build and test

Standard backend builds embed the checked-in `pipeline_js_guest.wasm`. Follow the guest build instructions when changing its Rust source or dependencies. [Guest build instructions](../backend/pipeline-js-guest/README.md)

Run the sandbox tests from the repository root.

```sh
cargo test --locked -p axum-api --lib pipeline_js
```
