# Pipeline JavaScript sandbox guest

This crate builds the WebAssembly module embedded by `axum_api::pipeline_js::JavaScriptSandbox`. Boa evaluates scripts and Oxc parses ECMAScript modules into ESTree JSON. Both operations run in a fresh Wasmi instance with bounded instruction fuel, stack, linear memory, and output size. The host linker supplies bounded random bytes and an empty environment. The guest uses a fixed clock and has no filesystem, networking, subprocess, or module-loading capabilities.

The checked-in module keeps a WASI toolchain out of ordinary backend builds. Rebuild it from this directory using Rust 1.98.1 and the committed lockfile.

```sh
rustup toolchain install 1.98.1 --profile minimal --target wasm32-wasip1
CARGO_ENCODED_RUSTFLAGS=$(printf '%s\037%s\037%s' \
  "--remap-path-prefix=$PWD=/pipeline-js-guest" \
  "--remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/cargo" \
  "--remap-path-prefix=$(rustc +1.98.1 --print sysroot)=/rust") \
  cargo +1.98.1 build --locked --release --target wasm32-wasip1
install -m 644 target/wasm32-wasip1/release/pipeline_js_guest.wasm pipeline_js_guest.wasm
cargo test -p axum-api --manifest-path ../../Cargo.toml --lib
```
