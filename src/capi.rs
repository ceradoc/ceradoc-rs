//! C ABI for the ceradoc-rs engine (#543): the FFI fallback tier used
//! by hosts that cannot load the magnus Ruby extension (Ruby Fiddle,
//! other language bindings). All functions are panic-safe at the
//! boundary: a panic becomes a `null` result plus a thread-local error
//! string.
//!
//! Calling convention:
//! - strings are UTF-8 byte pointers + lengths;
//! - every result buffer is owned by Rust and released with
//!   [`ceradoc_string_free`];
//! - an engine handle is an integer returned by
//!   [`ceradoc_engine_new`] and released by [`ceradoc_engine_free`];
//! - failures return a null pointer and store the message readable via
//!   [`ceradoc_last_error`].

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::CString;
use std::os::raw::c_char;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::ptr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use serde_json::Value;

use crate::Engine;

thread_local! {
    static LAST_ERROR: RefCell<CString> =
        RefCell::new(CString::new("").expect("empty cstring"));
}

fn set_error(message: &str) {
    let clean: String = message.chars().filter(|c| *c != '\0').collect();
    LAST_ERROR.with(|cell| {
        *cell.borrow_mut() = CString::new(clean).unwrap_or_default();
    });
}

/// The last error message on the calling thread (valid until the next
/// failing call on that thread). Never null; empty when no error.
#[no_mangle]
pub extern "C" fn ceradoc_last_error() -> *const c_char {
    LAST_ERROR.with(|cell| cell.borrow().as_ptr())
}

static ENGINES: OnceLock<Mutex<HashMap<u64, Arc<Engine>>>> = OnceLock::new();
static NEXT_HANDLE: AtomicU64 = AtomicU64::new(1);

fn engines() -> &'static Mutex<HashMap<u64, Arc<Engine>>> {
    ENGINES.get_or_init(|| Mutex::new(HashMap::new()))
}

fn parse_input(ptr: *const u8, len: usize) -> Result<String, String> {
    if len == 0 {
        return Ok(String::new());
    }
    if ptr.is_null() {
        return Err("null input pointer".to_string());
    }
    let bytes = unsafe { std::slice::from_raw_parts(ptr, len) };
    std::str::from_utf8(bytes)
        .map(str::to_string)
        .map_err(|e| format!("input is not UTF-8: {e}"))
}

fn output_buffer(text: String, out_len: *mut usize) -> *mut u8 {
    let boxed = text.into_bytes().into_boxed_slice();
    let len = boxed.len();
    unsafe {
        if !out_len.is_null() {
            *out_len = len;
        }
    }
    Box::into_raw(boxed) as *mut u8
}

fn guard(out_len: *mut usize, func: impl FnOnce() -> Result<String, String>) -> *mut u8 {
    if !out_len.is_null() {
        unsafe {
            *out_len = 0;
        }
    }
    match catch_unwind(AssertUnwindSafe(func)) {
        Ok(Ok(text)) => output_buffer(text, out_len),
        Ok(Err(error)) => {
            set_error(&error);
            ptr::null_mut()
        }
        Err(_) => {
            set_error("engine panic");
            ptr::null_mut()
        }
    }
}

fn json_text(value: &Value) -> Result<String, String> {
    serde_json::to_string(value).map_err(|e| format!("json: {e}"))
}

fn engine_for(handle: u64) -> Result<Arc<Engine>, String> {
    engines()
        .lock()
        .map_err(|_| "engine registry poisoned".to_string())?
        .get(&handle)
        .cloned()
        .ok_or_else(|| format!("unknown engine handle {handle}"))
}

/// Load a sealed artifact and return its engine handle (0 on error).
#[no_mangle]
pub extern "C" fn ceradoc_engine_new(artifact_ptr: *const u8, artifact_len: usize) -> u64 {
    let result = catch_unwind(AssertUnwindSafe(|| -> Result<u64, String> {
        let text = parse_input(artifact_ptr, artifact_len)?;
        let engine = Engine::new(&text)?;
        let handle = NEXT_HANDLE.fetch_add(1, Ordering::SeqCst);
        engines()
            .lock()
            .map_err(|_| "engine registry poisoned".to_string())?
            .insert(handle, Arc::new(engine));
        Ok(handle)
    }));
    match result {
        Ok(Ok(handle)) => handle,
        Ok(Err(error)) => {
            set_error(&error);
            0
        }
        Err(_) => {
            set_error("engine panic");
            0
        }
    }
}

/// Release an engine handle (1 when released, 0 when unknown).
#[no_mangle]
pub extern "C" fn ceradoc_engine_free(handle: u64) -> i32 {
    match engines().lock() {
        Ok(mut map) => i32::from(map.remove(&handle).is_some()),
        Err(_) => {
            set_error("engine registry poisoned");
            0
        }
    }
}

/// Number of live engine handles (diagnostics / tests).
#[no_mangle]
pub extern "C" fn ceradoc_engine_count() -> u64 {
    engines().lock().map(|map| map.len() as u64).unwrap_or(0)
}

/// Parse `input` as a document through the handle's engine.
#[no_mangle]
pub extern "C" fn ceradoc_engine_parse_document(
    handle: u64,
    input_ptr: *const u8,
    input_len: usize,
    out_len: *mut usize,
) -> *mut u8 {
    guard(out_len, || {
        let engine = engine_for(handle)?;
        let input = parse_input(input_ptr, input_len)?;
        let value = engine.parse("document", &input)?;
        json_text(&value)
    })
}

/// Parse `input` and transform the format model into CoreModel hub JSON.
#[no_mangle]
pub extern "C" fn ceradoc_engine_parse_to_core(
    handle: u64,
    input_ptr: *const u8,
    input_len: usize,
    out_len: *mut usize,
) -> *mut u8 {
    guard(out_len, || {
        let engine = engine_for(handle)?;
        let input = parse_input(input_ptr, input_len)?;
        let value = engine.parse_to_core(&input)?;
        json_text(&value)
    })
}

/// Parse `input` and transform the format model into CoreModel hub JSON,
/// including in-memory definition-list inline children fields.
#[no_mangle]
pub extern "C" fn ceradoc_engine_parse_to_core_rich(
    handle: u64,
    input_ptr: *const u8,
    input_len: usize,
    out_len: *mut usize,
) -> *mut u8 {
    guard(out_len, || {
        let engine = engine_for(handle)?;
        let input = parse_input(input_ptr, input_len)?;
        let value = engine.parse_to_core_rich(&input)?;
        json_text(&value)
    })
}

/// The raw capture tree of `input` at `entry`.
#[no_mangle]
pub extern "C" fn ceradoc_engine_parse_shape(
    handle: u64,
    entry_ptr: *const u8,
    entry_len: usize,
    input_ptr: *const u8,
    input_len: usize,
    out_len: *mut usize,
) -> *mut u8 {
    guard(out_len, || {
        let engine = engine_for(handle)?;
        let entry = parse_input(entry_ptr, entry_len)?;
        let input = parse_input(input_ptr, input_len)?;
        let value = engine.parse_shape(&entry, &input)?;
        json_text(&value)
    })
}

/// Parse `input` and serialize it back to AsciiDoc text.
#[no_mangle]
pub extern "C" fn ceradoc_engine_to_adoc(
    handle: u64,
    input_ptr: *const u8,
    input_len: usize,
    out_len: *mut usize,
) -> *mut u8 {
    guard(out_len, || {
        let engine = engine_for(handle)?;
        let input = parse_input(input_ptr, input_len)?;
        engine.to_adoc(&input)
    })
}

/// Serialize CoreModel hub JSON (JSON text) to AsciiDoc text.
#[no_mangle]
pub extern "C" fn ceradoc_engine_serialize_core_to_adoc(
    handle: u64,
    core_ptr: *const u8,
    core_len: usize,
    out_len: *mut usize,
) -> *mut u8 {
    guard(out_len, || {
        let engine = engine_for(handle)?;
        let core_text = parse_input(core_ptr, core_len)?;
        let core: Value =
            serde_json::from_str(&core_text).map_err(|e| format!("core json: {e}"))?;
        engine.serialize_core_to_adoc(&core)
    })
}

/// Bytes-in -> bytes-out AsciiDoc to Markdown conversion.
#[no_mangle]
pub extern "C" fn ceradoc_engine_convert_asciidoc_to_markdown(
    handle: u64,
    input_ptr: *const u8,
    input_len: usize,
    out_len: *mut usize,
) -> *mut u8 {
    guard(out_len, || {
        let engine = engine_for(handle)?;
        let input = parse_input(input_ptr, input_len)?;
        engine.convert_asciidoc_to_markdown(&input)
    })
}

/// Inflate a raw capture tree (JSON text) through the handle's engine.
#[no_mangle]
pub extern "C" fn ceradoc_engine_inflate(
    handle: u64,
    raw_ptr: *const u8,
    raw_len: usize,
    out_len: *mut usize,
) -> *mut u8 {
    guard(out_len, || {
        let engine = engine_for(handle)?;
        let raw_text = parse_input(raw_ptr, raw_len)?;
        let raw: Value = serde_json::from_str(&raw_text).map_err(|e| format!("raw json: {e}"))?;
        let value = engine.inflate(&raw)?;
        json_text(&value)
    })
}

/// Compile `.parg` source (with an optional model-bindings JSON table)
/// to its sealed artifact text.
#[no_mangle]
pub extern "C" fn ceradoc_compile_artifact(
    source_ptr: *const u8,
    source_len: usize,
    bindings_ptr: *const u8,
    bindings_len: usize,
    out_len: *mut usize,
) -> *mut u8 {
    guard(out_len, || {
        let source = parse_input(source_ptr, source_len)?;
        let bindings = if bindings_len == 0 {
            None
        } else {
            let text = parse_input(bindings_ptr, bindings_len)?;
            Some(serde_json::from_str::<Value>(&text).map_err(|e| format!("bindings json: {e}"))?)
        };
        crate::compile_artifact(&source, bindings.as_ref())
    })
}

/// Parse Markdown input to its format-model wire JSON text.
#[no_mangle]
pub extern "C" fn ceradoc_parse_markdown(
    input_ptr: *const u8,
    input_len: usize,
    out_len: *mut usize,
) -> *mut u8 {
    guard(out_len, || {
        let input = parse_input(input_ptr, input_len)?;
        let value = crate::parse_markdown(&input)?;
        json_text(&value)
    })
}

/// Serialize Markdown format-model wire JSON text to Markdown text.
#[no_mangle]
pub extern "C" fn ceradoc_serialize_markdown_model(
    model_ptr: *const u8,
    model_len: usize,
    out_len: *mut usize,
) -> *mut u8 {
    guard(out_len, || {
        let text = parse_input(model_ptr, model_len)?;
        let model: Value =
            serde_json::from_str(&text).map_err(|e| format!("format model json: {e}"))?;
        crate::serialize_md_model(&model)
    })
}

/// Transform Markdown format-model wire JSON text to CoreModel hub JSON text.
#[no_mangle]
pub extern "C" fn ceradoc_md_to_core(
    model_ptr: *const u8,
    model_len: usize,
    out_len: *mut usize,
) -> *mut u8 {
    guard(out_len, || {
        let text = parse_input(model_ptr, model_len)?;
        let model: Value =
            serde_json::from_str(&text).map_err(|e| format!("format model json: {e}"))?;
        let value = crate::md_to_core(&model)?;
        json_text(&value)
    })
}

/// Transform CoreModel hub JSON text to Markdown format-model wire JSON text.
#[no_mangle]
pub extern "C" fn ceradoc_md_from_core(
    core_ptr: *const u8,
    core_len: usize,
    out_len: *mut usize,
) -> *mut u8 {
    guard(out_len, || {
        let text = parse_input(core_ptr, core_len)?;
        let core: Value = serde_json::from_str(&text).map_err(|e| format!("core json: {e}"))?;
        let value = crate::md_from_core(&core)?;
        json_text(&value)
    })
}

/// Transform an AsciiDoc format-model node, array, or document JSON text
/// to CoreModel hub JSON text.
#[no_mangle]
pub extern "C" fn ceradoc_adoc_transform_value(
    model_ptr: *const u8,
    model_len: usize,
    out_len: *mut usize,
) -> *mut u8 {
    guard(out_len, || {
        let text = parse_input(model_ptr, model_len)?;
        let model: Value =
            serde_json::from_str(&text).map_err(|e| format!("format model json: {e}"))?;
        let value = crate::adoc_core::adoc_element_to_core(&model)?;
        json_text(&value)
    })
}

/// Transform AsciiDoc format-model wire JSON text to CoreModel hub JSON text.
#[no_mangle]
pub extern "C" fn ceradoc_adoc_to_core(
    model_ptr: *const u8,
    model_len: usize,
    out_len: *mut usize,
) -> *mut u8 {
    guard(out_len, || {
        let text = parse_input(model_ptr, model_len)?;
        let model: Value =
            serde_json::from_str(&text).map_err(|e| format!("format model json: {e}"))?;
        let value = crate::adoc_core::adoc_to_core(&model)?;
        json_text(&value)
    })
}

/// Transform CoreModel hub JSON text to AsciiDoc format-model wire JSON text.
#[no_mangle]
pub extern "C" fn ceradoc_adoc_from_core(
    core_ptr: *const u8,
    core_len: usize,
    out_len: *mut usize,
) -> *mut u8 {
    guard(out_len, || {
        let text = parse_input(core_ptr, core_len)?;
        let core: Value = serde_json::from_str(&text).map_err(|e| format!("core json: {e}"))?;
        let value = crate::adoc_serialize::from_core_model(&core)?;
        json_text(&value)
    })
}

/// Transform Selagraph format-model wire JSON text to CoreModel hub JSON text.
#[no_mangle]
pub extern "C" fn ceradoc_selagraph_to_core(
    model_ptr: *const u8,
    model_len: usize,
    out_len: *mut usize,
) -> *mut u8 {
    guard(out_len, || {
        let text = parse_input(model_ptr, model_len)?;
        let model: Value =
            serde_json::from_str(&text).map_err(|e| format!("format model json: {e}"))?;
        let value = crate::selagraph_core::selagraph_to_core(&model)?;
        json_text(&value)
    })
}

/// Transform CoreModel hub JSON text to Selagraph format-model wire JSON text.
#[no_mangle]
pub extern "C" fn ceradoc_selagraph_from_core(
    core_ptr: *const u8,
    core_len: usize,
    out_len: *mut usize,
) -> *mut u8 {
    guard(out_len, || {
        let text = parse_input(core_ptr, core_len)?;
        let core: Value = serde_json::from_str(&text).map_err(|e| format!("core json: {e}"))?;
        let value = crate::selagraph_core::selagraph_from_core(&core)?;
        json_text(&value)
    })
}

/// Serialize Selagraph format-model wire JSON text to Selagraph text.
#[no_mangle]
pub extern "C" fn ceradoc_serialize_selagraph_model(
    model_ptr: *const u8,
    model_len: usize,
    out_len: *mut usize,
) -> *mut u8 {
    guard(out_len, || {
        let text = parse_input(model_ptr, model_len)?;
        let model: Value =
            serde_json::from_str(&text).map_err(|e| format!("format model json: {e}"))?;
        crate::selagraph_serialize::serialize_selagraph_model(&model)
    })
}

/// Parse `input` as Selagraph and transform the format model into CoreModel
/// hub JSON through the handle's engine.
#[no_mangle]
pub extern "C" fn ceradoc_engine_parse_selagraph_to_core(
    handle: u64,
    input_ptr: *const u8,
    input_len: usize,
    out_len: *mut usize,
) -> *mut u8 {
    guard(out_len, || {
        let engine = engine_for(handle)?;
        let input = parse_input(input_ptr, input_len)?;
        let value = engine.parse_selagraph_to_core(&input)?;
        json_text(&value)
    })
}

/// Serialize CoreModel hub JSON (JSON text) to Selagraph text through the
/// handle's engine.
#[no_mangle]
pub extern "C" fn ceradoc_engine_serialize_core_to_selagraph(
    handle: u64,
    core_ptr: *const u8,
    core_len: usize,
    out_len: *mut usize,
) -> *mut u8 {
    guard(out_len, || {
        let engine = engine_for(handle)?;
        let core_text = parse_input(core_ptr, core_len)?;
        let core: Value =
            serde_json::from_str(&core_text).map_err(|e| format!("core json: {e}"))?;
        engine.serialize_core_to_selagraph(&core)
    })
}

/// Parse `input` as Selagraph and serialize it back to Selagraph text.
#[no_mangle]
pub extern "C" fn ceradoc_engine_to_selagraph(
    handle: u64,
    input_ptr: *const u8,
    input_len: usize,
    out_len: *mut usize,
) -> *mut u8 {
    guard(out_len, || {
        let engine = engine_for(handle)?;
        let input = parse_input(input_ptr, input_len)?;
        engine.to_selagraph(&input)
    })
}

/// Bytes-in -> bytes-out Selagraph to Markdown conversion.
#[no_mangle]
pub extern "C" fn ceradoc_engine_convert_selagraph_to_markdown(
    handle: u64,
    input_ptr: *const u8,
    input_len: usize,
    out_len: *mut usize,
) -> *mut u8 {
    guard(out_len, || {
        let engine = engine_for(handle)?;
        let input = parse_input(input_ptr, input_len)?;
        engine.convert_selagraph_to_markdown(&input)
    })
}

/// Bytes-in -> bytes-out Selagraph to AsciiDoc conversion.
#[no_mangle]
pub extern "C" fn ceradoc_engine_convert_selagraph_to_asciidoc(
    handle: u64,
    input_ptr: *const u8,
    input_len: usize,
    out_len: *mut usize,
) -> *mut u8 {
    guard(out_len, || {
        let engine = engine_for(handle)?;
        let input = parse_input(input_ptr, input_len)?;
        engine.convert_selagraph_to_asciidoc(&input)
    })
}

/// Transform LaTeX format-model wire JSON text to CoreModel hub JSON text.
#[no_mangle]
pub extern "C" fn ceradoc_latex_to_core(
    model_ptr: *const u8,
    model_len: usize,
    out_len: *mut usize,
) -> *mut u8 {
    guard(out_len, || {
        let text = parse_input(model_ptr, model_len)?;
        let model: Value =
            serde_json::from_str(&text).map_err(|e| format!("format model json: {e}"))?;
        let value = crate::latex_core::latex_to_core(&model)?;
        json_text(&value)
    })
}

/// Transform CoreModel hub JSON text to LaTeX format-model wire JSON text.
#[no_mangle]
pub extern "C" fn ceradoc_latex_from_core(
    core_ptr: *const u8,
    core_len: usize,
    out_len: *mut usize,
) -> *mut u8 {
    guard(out_len, || {
        let text = parse_input(core_ptr, core_len)?;
        let core: Value = serde_json::from_str(&text).map_err(|e| format!("core json: {e}"))?;
        let value = crate::latex_core::latex_from_core(&core)?;
        json_text(&value)
    })
}

/// Serialize LaTeX format-model wire JSON text to LaTeX text.
#[no_mangle]
pub extern "C" fn ceradoc_serialize_latex_model(
    model_ptr: *const u8,
    model_len: usize,
    out_len: *mut usize,
) -> *mut u8 {
    guard(out_len, || {
        let text = parse_input(model_ptr, model_len)?;
        let model: Value =
            serde_json::from_str(&text).map_err(|e| format!("format model json: {e}"))?;
        crate::latex_serialize::serialize_latex_model(&model)
    })
}

/// Parse `input` as LaTeX and transform the format model into CoreModel hub
/// JSON through the handle's engine.
#[no_mangle]
pub extern "C" fn ceradoc_engine_parse_latex_to_core(
    handle: u64,
    input_ptr: *const u8,
    input_len: usize,
    out_len: *mut usize,
) -> *mut u8 {
    guard(out_len, || {
        let engine = engine_for(handle)?;
        let input = parse_input(input_ptr, input_len)?;
        let value = engine.parse_latex_to_core(&input)?;
        json_text(&value)
    })
}

/// Serialize CoreModel hub JSON (JSON text) to LaTeX text through the
/// handle's engine.
#[no_mangle]
pub extern "C" fn ceradoc_engine_serialize_core_to_latex(
    handle: u64,
    core_ptr: *const u8,
    core_len: usize,
    out_len: *mut usize,
) -> *mut u8 {
    guard(out_len, || {
        let engine = engine_for(handle)?;
        let core_text = parse_input(core_ptr, core_len)?;
        let core: Value =
            serde_json::from_str(&core_text).map_err(|e| format!("core json: {e}"))?;
        engine.serialize_core_to_latex(&core)
    })
}

/// Parse `input` as LaTeX and serialize it back to LaTeX text.
#[no_mangle]
pub extern "C" fn ceradoc_engine_to_latex(
    handle: u64,
    input_ptr: *const u8,
    input_len: usize,
    out_len: *mut usize,
) -> *mut u8 {
    guard(out_len, || {
        let engine = engine_for(handle)?;
        let input = parse_input(input_ptr, input_len)?;
        engine.to_latex(&input)
    })
}

/// Bytes-in -> bytes-out LaTeX to Markdown conversion.
#[no_mangle]
pub extern "C" fn ceradoc_engine_convert_latex_to_markdown(
    handle: u64,
    input_ptr: *const u8,
    input_len: usize,
    out_len: *mut usize,
) -> *mut u8 {
    guard(out_len, || {
        let engine = engine_for(handle)?;
        let input = parse_input(input_ptr, input_len)?;
        engine.convert_latex_to_markdown(&input)
    })
}

/// Bytes-in -> bytes-out LaTeX to AsciiDoc conversion.
#[no_mangle]
pub extern "C" fn ceradoc_engine_convert_latex_to_asciidoc(
    handle: u64,
    input_ptr: *const u8,
    input_len: usize,
    out_len: *mut usize,
) -> *mut u8 {
    guard(out_len, || {
        let engine = engine_for(handle)?;
        let input = parse_input(input_ptr, input_len)?;
        engine.convert_latex_to_asciidoc(&input)
    })
}

/// Transform an RST format-model JSON document (JSON text) to the CoreModel
/// hub JSON.
#[no_mangle]
pub extern "C" fn ceradoc_rst_to_core(
    model_ptr: *const u8,
    model_len: usize,
    out_len: *mut usize,
) -> *mut u8 {
    guard(out_len, || {
        let model_text = parse_input(model_ptr, model_len)?;
        let model: Value =
            serde_json::from_str(&model_text).map_err(|e| format!("rst model json: {e}"))?;
        let value = crate::rst_core::rst_to_core(&model)?;
        json_text(&value)
    })
}

/// Transform a CoreModel hub JSON document (JSON text) to the RST
/// format-model JSON.
#[no_mangle]
pub extern "C" fn ceradoc_rst_from_core(
    core_ptr: *const u8,
    core_len: usize,
    out_len: *mut usize,
) -> *mut u8 {
    guard(out_len, || {
        let core_text = parse_input(core_ptr, core_len)?;
        let core: Value =
            serde_json::from_str(&core_text).map_err(|e| format!("core json: {e}"))?;
        let value = crate::rst_core::rst_from_core(&core)?;
        json_text(&value)
    })
}

/// Serialize an RST format-model JSON document (JSON text) to
/// reStructuredText text.
#[no_mangle]
pub extern "C" fn ceradoc_serialize_rst_model(
    model_ptr: *const u8,
    model_len: usize,
    out_len: *mut usize,
) -> *mut u8 {
    guard(out_len, || {
        let model_text = parse_input(model_ptr, model_len)?;
        let model: Value =
            serde_json::from_str(&model_text).map_err(|e| format!("rst model json: {e}"))?;
        crate::rst_serialize::serialize_rst_model(&model)
    })
}

/// Parse `input` as reStructuredText and transform it to the CoreModel hub
/// JSON through the handle's engine.
#[no_mangle]
pub extern "C" fn ceradoc_engine_parse_rst_to_core(
    handle: u64,
    input_ptr: *const u8,
    input_len: usize,
    out_len: *mut usize,
) -> *mut u8 {
    guard(out_len, || {
        let engine = engine_for(handle)?;
        let input = parse_input(input_ptr, input_len)?;
        let value = engine.parse_rst_to_core(&input)?;
        json_text(&value)
    })
}

/// Serialize CoreModel hub JSON (JSON text) to reStructuredText text through
/// the handle's engine.
#[no_mangle]
pub extern "C" fn ceradoc_engine_serialize_core_to_rst(
    handle: u64,
    core_ptr: *const u8,
    core_len: usize,
    out_len: *mut usize,
) -> *mut u8 {
    guard(out_len, || {
        let engine = engine_for(handle)?;
        let core_text = parse_input(core_ptr, core_len)?;
        let core: Value =
            serde_json::from_str(&core_text).map_err(|e| format!("core json: {e}"))?;
        engine.serialize_core_to_rst(&core)
    })
}

/// Parse `input` as reStructuredText and serialize it back to
/// reStructuredText text.
#[no_mangle]
pub extern "C" fn ceradoc_engine_to_rst(
    handle: u64,
    input_ptr: *const u8,
    input_len: usize,
    out_len: *mut usize,
) -> *mut u8 {
    guard(out_len, || {
        let engine = engine_for(handle)?;
        let input = parse_input(input_ptr, input_len)?;
        engine.to_rst(&input)
    })
}

/// Bytes-in -> bytes-out reStructuredText to Markdown conversion.
#[no_mangle]
pub extern "C" fn ceradoc_engine_convert_rst_to_markdown(
    handle: u64,
    input_ptr: *const u8,
    input_len: usize,
    out_len: *mut usize,
) -> *mut u8 {
    guard(out_len, || {
        let engine = engine_for(handle)?;
        let input = parse_input(input_ptr, input_len)?;
        engine.convert_rst_to_markdown(&input)
    })
}

/// Bytes-in -> bytes-out reStructuredText to AsciiDoc conversion.
#[no_mangle]
pub extern "C" fn ceradoc_engine_convert_rst_to_asciidoc(
    handle: u64,
    input_ptr: *const u8,
    input_len: usize,
    out_len: *mut usize,
) -> *mut u8 {
    guard(out_len, || {
        let engine = engine_for(handle)?;
        let input = parse_input(input_ptr, input_len)?;
        engine.convert_rst_to_asciidoc(&input)
    })
}

/// Transform a CHAM format-model JSON document (JSON text) to the CoreModel
/// hub JSON.
#[no_mangle]
pub extern "C" fn ceradoc_cham_to_core(
    model_ptr: *const u8,
    model_len: usize,
    out_len: *mut usize,
) -> *mut u8 {
    guard(out_len, || {
        let model_text = parse_input(model_ptr, model_len)?;
        let model: Value =
            serde_json::from_str(&model_text).map_err(|e| format!("cham model json: {e}"))?;
        let value = crate::cham_core::cham_to_core(&model)?;
        json_text(&value)
    })
}

/// Transform a CoreModel hub JSON document (JSON text) to the CHAM
/// format-model JSON.
#[no_mangle]
pub extern "C" fn ceradoc_cham_from_core(
    core_ptr: *const u8,
    core_len: usize,
    out_len: *mut usize,
) -> *mut u8 {
    guard(out_len, || {
        let core_text = parse_input(core_ptr, core_len)?;
        let core: Value =
            serde_json::from_str(&core_text).map_err(|e| format!("core json: {e}"))?;
        let value = crate::cham_core::cham_from_core(&core)?;
        json_text(&value)
    })
}

/// Serialize a CHAM format-model JSON document (JSON text) to CHAM text.
#[no_mangle]
pub extern "C" fn ceradoc_serialize_cham_model(
    model_ptr: *const u8,
    model_len: usize,
    out_len: *mut usize,
) -> *mut u8 {
    guard(out_len, || {
        let model_text = parse_input(model_ptr, model_len)?;
        let model: Value =
            serde_json::from_str(&model_text).map_err(|e| format!("cham model json: {e}"))?;
        crate::cham_serialize::serialize_cham_model(&model)
    })
}

/// Parse `input` as CHAM and transform it to the CoreModel hub JSON through
/// the handle's engine.
#[no_mangle]
pub extern "C" fn ceradoc_engine_parse_cham_to_core(
    handle: u64,
    input_ptr: *const u8,
    input_len: usize,
    out_len: *mut usize,
) -> *mut u8 {
    guard(out_len, || {
        let engine = engine_for(handle)?;
        let input = parse_input(input_ptr, input_len)?;
        let value = engine.parse_cham_to_core(&input)?;
        json_text(&value)
    })
}

/// Serialize CoreModel hub JSON (JSON text) to CHAM text through the
/// handle's engine.
#[no_mangle]
pub extern "C" fn ceradoc_engine_serialize_core_to_cham(
    handle: u64,
    core_ptr: *const u8,
    core_len: usize,
    out_len: *mut usize,
) -> *mut u8 {
    guard(out_len, || {
        let engine = engine_for(handle)?;
        let core_text = parse_input(core_ptr, core_len)?;
        let core: Value =
            serde_json::from_str(&core_text).map_err(|e| format!("core json: {e}"))?;
        engine.serialize_core_to_cham(&core)
    })
}

/// Parse `input` as CHAM and serialize it back to CHAM text.
#[no_mangle]
pub extern "C" fn ceradoc_engine_to_cham(
    handle: u64,
    input_ptr: *const u8,
    input_len: usize,
    out_len: *mut usize,
) -> *mut u8 {
    guard(out_len, || {
        let engine = engine_for(handle)?;
        let input = parse_input(input_ptr, input_len)?;
        engine.to_cham(&input)
    })
}

/// Bytes-in -> bytes-out CHAM to Markdown conversion.
#[no_mangle]
pub extern "C" fn ceradoc_engine_convert_cham_to_markdown(
    handle: u64,
    input_ptr: *const u8,
    input_len: usize,
    out_len: *mut usize,
) -> *mut u8 {
    guard(out_len, || {
        let engine = engine_for(handle)?;
        let input = parse_input(input_ptr, input_len)?;
        engine.convert_cham_to_markdown(&input)
    })
}

/// Bytes-in -> bytes-out CHAM to AsciiDoc conversion.
#[no_mangle]
pub extern "C" fn ceradoc_engine_convert_cham_to_asciidoc(
    handle: u64,
    input_ptr: *const u8,
    input_len: usize,
    out_len: *mut usize,
) -> *mut u8 {
    guard(out_len, || {
        let engine = engine_for(handle)?;
        let input = parse_input(input_ptr, input_len)?;
        engine.convert_cham_to_asciidoc(&input)
    })
}

/// Project a CoreModel hub JSON document (JSON text) to the OSCAL catalog
/// model wire (JSON text).
#[no_mangle]
pub extern "C" fn ceradoc_oscal_from_core(
    core_ptr: *const u8,
    core_len: usize,
    out_len: *mut usize,
) -> *mut u8 {
    guard(out_len, || {
        let core_text = parse_input(core_ptr, core_len)?;
        let core: Value =
            serde_json::from_str(&core_text).map_err(|e| format!("core json: {e}"))?;
        let value = crate::oscal_core::oscal_from_core(&core)?;
        json_text(&value)
    })
}

/// Serialize an OSCAL catalog model JSON document (JSON text) in the given
/// format (`"yaml"`, `"json"` or `"xml"`); `pretty` is non-zero for the
/// indented JSON spelling.
#[no_mangle]
pub extern "C" fn ceradoc_serialize_oscal_model(
    model_ptr: *const u8,
    model_len: usize,
    format_ptr: *const u8,
    format_len: usize,
    pretty: i32,
    out_len: *mut usize,
) -> *mut u8 {
    guard(out_len, || {
        let model_text = parse_input(model_ptr, model_len)?;
        let model: Value =
            serde_json::from_str(&model_text).map_err(|e| format!("oscal model json: {e}"))?;
        let format = parse_input(format_ptr, format_len)?;
        crate::oscal_serialize::serialize_oscal_model(&model, &format, pretty != 0)
    })
}

/// Serialize a CoreModel hub JSON document (JSON text) to OSCAL text in the
/// given format; an empty `uuid` (length 0) computes the catalog UUID.
#[no_mangle]
pub extern "C" fn ceradoc_core_to_oscal(
    core_ptr: *const u8,
    core_len: usize,
    format_ptr: *const u8,
    format_len: usize,
    pretty: i32,
    uuid_ptr: *const u8,
    uuid_len: usize,
    out_len: *mut usize,
) -> *mut u8 {
    guard(out_len, || {
        let core_text = parse_input(core_ptr, core_len)?;
        let core: Value =
            serde_json::from_str(&core_text).map_err(|e| format!("core json: {e}"))?;
        let format = parse_input(format_ptr, format_len)?;
        let uuid = parse_input(uuid_ptr, uuid_len)?;
        let uuid = if uuid.is_empty() { None } else { Some(uuid.as_str()) };
        crate::oscal_serialize::core_to_oscal(&core, &format, pretty != 0, uuid)
    })
}

/// Needs/provides view over CoreModel hub JSON text (JSON document
/// keyed by node id).
#[no_mangle]
pub extern "C" fn ceradoc_needs_provides(
    core_ptr: *const u8,
    core_len: usize,
    out_len: *mut usize,
) -> *mut u8 {
    guard(out_len, || {
        let text = parse_input(core_ptr, core_len)?;
        let core: Value = serde_json::from_str(&text).map_err(|e| format!("core json: {e}"))?;
        json_text(&crate::needs_provides::needs_provides(&core))
    })
}

/// Needs/provides view over a single CoreModel node JSON subtree.
#[no_mangle]
pub extern "C" fn ceradoc_node_needs_provides(
    node_ptr: *const u8,
    node_len: usize,
    out_len: *mut usize,
) -> *mut u8 {
    guard(out_len, || {
        let text = parse_input(node_ptr, node_len)?;
        let node: Value = serde_json::from_str(&text).map_err(|e| format!("node json: {e}"))?;
        json_text(&crate::needs_provides::node_needs_provides(&node))
    })
}

/// Semantic diff of two CoreModel hub JSON texts (JSON documents): the
/// `{"changes": [...]}` report of Ruby's `Ceradoc::Diff.compare(a, b)`
/// (ceradoc-rs#50).
#[no_mangle]
pub extern "C" fn ceradoc_diff_core(
    a_ptr: *const u8,
    a_len: usize,
    b_ptr: *const u8,
    b_len: usize,
    out_len: *mut usize,
) -> *mut u8 {
    guard(out_len, || {
        let a_text = parse_input(a_ptr, a_len)?;
        let b_text = parse_input(b_ptr, b_len)?;
        let a: Value = serde_json::from_str(&a_text).map_err(|e| format!("a core json: {e}"))?;
        let b: Value = serde_json::from_str(&b_text).map_err(|e| format!("b core json: {e}"))?;
        json_text(&crate::diff::report_value(&crate::diff::compare_core(
            &a, &b,
        )))
    })
}

/// Compile LML schema text into the sealed vocabulary table JSON
/// (ceradoc-rs#33). The LML lane is artifact-independent, like `diff_core`.
#[cfg(feature = "lml")]
#[no_mangle]
pub extern "C" fn ceradoc_lml_import(
    lml_ptr: *const u8,
    lml_len: usize,
    out_len: *mut usize,
) -> *mut u8 {
    guard(out_len, || {
        let lml_text = parse_input(lml_ptr, lml_len)?;
        crate::lml::lml_import(&lml_text)
    })
}

/// One class's definition from an LML vocabulary table JSON.
#[cfg(feature = "lml")]
#[no_mangle]
pub extern "C" fn ceradoc_lml_describe(
    import_ptr: *const u8,
    import_len: usize,
    class_ptr: *const u8,
    class_len: usize,
    out_len: *mut usize,
) -> *mut u8 {
    guard(out_len, || {
        let import_json = parse_input(import_ptr, import_len)?;
        let class_name = parse_input(class_ptr, class_len)?;
        crate::lml::lml_describe(&import_json, &class_name)
    })
}

/// Hydrate a data JSON as the LML model class's JSON wire.
#[cfg(feature = "lml")]
#[no_mangle]
pub extern "C" fn ceradoc_lml_fill(
    import_ptr: *const u8,
    import_len: usize,
    class_ptr: *const u8,
    class_len: usize,
    data_ptr: *const u8,
    data_len: usize,
    out_len: *mut usize,
) -> *mut u8 {
    guard(out_len, || {
        let import_json = parse_input(import_ptr, import_len)?;
        let class_name = parse_input(class_ptr, class_len)?;
        let data_json = parse_input(data_ptr, data_len)?;
        crate::lml::lml_fill(&import_json, &class_name, &data_json)
    })
}

/// Fill an LML model instance and serialize it through the model's own
/// mappings (`json`, `yaml`, `toml` or `xml`).
#[cfg(feature = "lml")]
#[no_mangle]
pub extern "C" fn ceradoc_lml_materialize(
    import_ptr: *const u8,
    import_len: usize,
    class_ptr: *const u8,
    class_len: usize,
    data_ptr: *const u8,
    data_len: usize,
    format_ptr: *const u8,
    format_len: usize,
    out_len: *mut usize,
) -> *mut u8 {
    guard(out_len, || {
        let import_json = parse_input(import_ptr, import_len)?;
        let class_name = parse_input(class_ptr, class_len)?;
        let data_json = parse_input(data_ptr, data_len)?;
        let format = parse_input(format_ptr, format_len)?;
        crate::lml::lml_materialize(&import_json, &class_name, &data_json, &format)
    })
}

/// Validate a data JSON against the imported LML class schema: the
/// diagnostics JSON list, empty (`[]`) when valid.
#[cfg(feature = "lml")]
#[no_mangle]
pub extern "C" fn ceradoc_lml_validate(
    import_ptr: *const u8,
    import_len: usize,
    class_ptr: *const u8,
    class_len: usize,
    data_ptr: *const u8,
    data_len: usize,
    out_len: *mut usize,
) -> *mut u8 {
    guard(out_len, || {
        let import_json = parse_input(import_ptr, import_len)?;
        let class_name = parse_input(class_ptr, class_len)?;
        let data_json = parse_input(data_ptr, data_len)?;
        crate::lml::lml_validate(&import_json, &class_name, &data_json)
    })
}

/// The runtime's JSON Schema for the imported LML vocabulary.
#[cfg(feature = "lml")]
#[no_mangle]
pub extern "C" fn ceradoc_lml_schema_json(
    import_ptr: *const u8,
    import_len: usize,
    root_ptr: *const u8,
    root_len: usize,
    out_len: *mut usize,
) -> *mut u8 {
    guard(out_len, || {
        let import_json = parse_input(import_ptr, import_len)?;
        let root = parse_input(root_ptr, root_len)?;
        crate::lml::lml_schema_json(&import_json, &root)
    })
}

fn bytes_input(ptr: *const u8, len: usize) -> Result<Vec<u8>, String> {
    if len == 0 {
        return Ok(Vec::new());
    }
    if ptr.is_null() {
        return Err("null input pointer".to_string());
    }
    let bytes = unsafe { std::slice::from_raw_parts(ptr, len) };
    Ok(bytes.to_vec())
}

fn guard_bytes(
    out_len: *mut usize,
    func: impl FnOnce() -> Result<Vec<u8>, String>,
) -> *mut u8 {
    if !out_len.is_null() {
        unsafe {
            *out_len = 0;
        }
    }
    match catch_unwind(AssertUnwindSafe(func)) {
        Ok(Ok(bytes)) => {
            let boxed = bytes.into_boxed_slice();
            let len = boxed.len();
            unsafe {
                if !out_len.is_null() {
                    *out_len = len;
                }
            }
            Box::into_raw(boxed) as *mut u8
        }
        Ok(Err(error)) => {
            set_error(&error);
            ptr::null_mut()
        }
        Err(_) => {
            set_error("engine panic");
            ptr::null_mut()
        }
    }
}

/// Parse an ODT package (ZIP bytes) into CoreModel hub JSON text.
#[no_mangle]
pub extern "C" fn ceradoc_odt_to_core(
    input_ptr: *const u8,
    input_len: usize,
    out_len: *mut usize,
) -> *mut u8 {
    guard(out_len, || {
        let input = bytes_input(input_ptr, input_len)?;
        let value = crate::odt_core::odt_to_core(&input)?;
        json_text(&value)
    })
}

/// Parse a DOCX package (ZIP bytes) into CoreModel hub JSON text.
#[no_mangle]
pub extern "C" fn ceradoc_docx_to_core(
    input_ptr: *const u8,
    input_len: usize,
    out_len: *mut usize,
) -> *mut u8 {
    guard(out_len, || {
        let input = bytes_input(input_ptr, input_len)?;
        let value = crate::docx_core::docx_to_core(&input)?;
        json_text(&value)
    })
}

/// Serialize CoreModel hub JSON text to DOCX package bytes.
#[no_mangle]
pub extern "C" fn ceradoc_core_to_docx(
    core_ptr: *const u8,
    core_len: usize,
    out_len: *mut usize,
) -> *mut u8 {
    guard_bytes(out_len, || {
        let text = parse_input(core_ptr, core_len)?;
        let core: Value = serde_json::from_str(&text).map_err(|e| format!("core json: {e}"))?;
        crate::docx_core::core_to_docx(&core)
    })
}

/// Parse ODT package bytes into CoreModel hub JSON through the handle's
/// engine.
#[no_mangle]
pub extern "C" fn ceradoc_engine_parse_odt_to_core(
    handle: u64,
    input_ptr: *const u8,
    input_len: usize,
    out_len: *mut usize,
) -> *mut u8 {
    guard(out_len, || {
        let engine = engine_for(handle)?;
        let input = bytes_input(input_ptr, input_len)?;
        let value = engine.parse_odt_to_core(&input)?;
        json_text(&value)
    })
}

/// Parse DOCX package bytes into CoreModel hub JSON through the handle's
/// engine.
#[no_mangle]
pub extern "C" fn ceradoc_engine_parse_docx_to_core(
    handle: u64,
    input_ptr: *const u8,
    input_len: usize,
    out_len: *mut usize,
) -> *mut u8 {
    guard(out_len, || {
        let engine = engine_for(handle)?;
        let input = bytes_input(input_ptr, input_len)?;
        let value = engine.parse_docx_to_core(&input)?;
        json_text(&value)
    })
}

/// Serialize CoreModel hub JSON to DOCX package bytes through the
/// handle's engine.
#[no_mangle]
pub extern "C" fn ceradoc_engine_serialize_core_to_docx(
    handle: u64,
    core_ptr: *const u8,
    core_len: usize,
    out_len: *mut usize,
) -> *mut u8 {
    guard_bytes(out_len, || {
        let engine = engine_for(handle)?;
        let core_text = parse_input(core_ptr, core_len)?;
        let core: Value =
            serde_json::from_str(&core_text).map_err(|e| format!("core json: {e}"))?;
        engine.serialize_core_to_docx(&core)
    })
}

/// Release a result buffer returned by any FFI function.
#[no_mangle]
pub extern "C" fn ceradoc_string_free(ptr: *mut u8, len: usize) {
    if ptr.is_null() {
        return;
    }
    let slice = ptr::slice_from_raw_parts_mut(ptr, len);
    unsafe {
        drop(Box::from_raw(slice));
    }
}
