use boa_engine::{
    Context, JsNativeError, JsResult, JsString, JsValue, NativeFunction, Source, context::time::FixedClock,
    js_string, module::IdleModuleLoader,
};
use oxc_allocator::Allocator;
use oxc_parser::{ParseOptions, Parser};
use oxc_span::SourceType;
use std::rc::Rc;

const MAX_OUTPUT_BYTES: usize = 1024 * 1024;
const MAX_HOST_REPLY_BYTES: u32 = 4 * 1024 * 1024;

#[link(wasm_import_module = "critical")]
unsafe extern "C" {
    /// Hand a UTF-8 request to the host. Returns the reply length. The host keeps the reply
    /// until `host_take` copies it into guest memory. A host failure traps instead of returning.
    fn host_call(ptr: *const u8, len: u32) -> u32;
    /// Copy the pending reply into `ptr`, which must have room for the length `host_call` returned.
    fn host_take(ptr: *mut u8);
}

#[unsafe(no_mangle)]
pub extern "C" fn allocate(len: u32) -> *mut u8 {
    Box::into_raw(vec![0_u8; len as usize].into_boxed_slice()).cast()
}

/// # Safety
/// `ptr` and `len` must describe the input allocation returned by `allocate`.
/// The instance is discarded after the host reads the response.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn run(ptr: *const u8, len: u32, operation: u32) -> u64 {
    let input = unsafe { std::slice::from_raw_parts(ptr, len as usize) };
    let (status, output) = match std::str::from_utf8(input) {
        Ok(source) => match operation {
            0 | 2 => match eval_script(source, operation == 2) {
                Ok(value) => (0, value),
                Err(error) => (1, error.to_string()),
            },
            1 => match parse_module(source) {
                Ok(ast) => (0, ast),
                Err(error) => (1, error),
            },
            _ => unreachable!("unknown operation"),
        },
        Err(_) => unreachable!("source must be UTF-8"),
    };

    let response = if output.len() <= MAX_OUTPUT_BYTES {
        let mut response = Vec::with_capacity(1 + output.len());
        response.push(status);
        response.extend(output.into_bytes());
        response
    } else {
        vec![2]
    };
    let len = response.len() as u64;
    let ptr = Box::into_raw(response.into_boxed_slice()).cast::<u8>() as u32;
    (u64::from(ptr) << 32) | len
}

/// `__crit_host(request)` sends one string to the host and returns its string reply.
fn crit_host(_: &JsValue, args: &[JsValue], _: &mut Context) -> JsResult<JsValue> {
    let request = args
        .first()
        .and_then(JsValue::as_string)
        .ok_or_else(|| JsNativeError::typ().with_message("__crit_host expects a string"))?
        .to_std_string_escaped();
    let len = unsafe { host_call(request.as_ptr(), request.len() as u32) };
    if len > MAX_HOST_REPLY_BYTES {
        return Err(JsNativeError::range()
            .with_message("host reply too large")
            .into());
    }
    let mut reply = vec![0_u8; len as usize];
    unsafe { host_take(reply.as_mut_ptr()) };
    let reply = String::from_utf8(reply)
        .map_err(|_| JsNativeError::typ().with_message("host reply is not UTF-8"))?;
    Ok(JsValue::from(JsString::from(reply.as_str())))
}

fn eval_script(source: &str, with_host: bool) -> JsResult<String> {
    let mut ctx = Context::builder()
        .module_loader(Rc::new(IdleModuleLoader))
        .clock(Rc::new(FixedClock::default()))
        .can_block(false)
        .build()?;
    if with_host {
        ctx.register_global_callable(
            js_string!("__crit_host"),
            1,
            NativeFunction::from_fn_ptr(crit_host),
        )?;
    }
    let json = ctx.global_object().get(js_string!("JSON"), &mut ctx)?;
    let stringify = json
        .as_object()
        .expect("JSON intrinsic")
        .get(js_string!("stringify"), &mut ctx)?;
    let stringify = stringify.as_callable().expect("JSON.stringify intrinsic");

    let value = ctx.eval(Source::from_bytes(source))?;
    if value.is_promise() {
        return Err(JsNativeError::typ()
            .with_message("evaluation must return a synchronous result")
            .into());
    }
    let output = stringify.call(&JsValue::undefined(), &[value], &mut ctx)?;
    Ok(output
        .as_string()
        .map_or_else(String::new, |json| json.to_std_string_escaped()))
}

fn parse_module(source: &str) -> Result<String, String> {
    let allocator = Allocator::new();
    let parsed = Parser::new(&allocator, source, SourceType::mjs())
        .with_options(ParseOptions {
            parse_regular_expression: true,
            preserve_parens: false,
            ..ParseOptions::default()
        })
        .parse();

    if let Some(error) = parsed.errors.first() {
        return Err(error.to_string());
    }
    Ok(parsed.program.to_estree_js_json(true))
}
