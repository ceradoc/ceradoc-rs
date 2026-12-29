//! C ABI contract tests (#543): the FFI fallback tier's exported
//! functions parse, inflate, compile, and report errors over pointer +
//! length pairs without leaking or panicking.

use std::ffi::CStr;
use std::fs;
use std::path::PathBuf;

use ceradoc::capi::{
    ceradoc_compile_artifact, ceradoc_diff_core, ceradoc_engine_count, ceradoc_engine_free,
    ceradoc_engine_new, ceradoc_engine_parse_document, ceradoc_engine_parse_shape,
    ceradoc_engine_parse_to_core, ceradoc_last_error, ceradoc_string_free,
};

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

unsafe fn take_buffer(ptr: *mut u8, len: usize) -> String {
    let bytes = std::slice::from_raw_parts(ptr, len).to_vec();
    ceradoc_string_free(ptr, len);
    String::from_utf8(bytes).expect("utf-8 output")
}

fn last_error() -> String {
    unsafe { CStr::from_ptr(ceradoc_last_error()) }
        .to_string_lossy()
        .into_owned()
}

#[test]
fn c_abi_engine_parse_and_error_paths() {
    let artifact = fs::read_to_string(repo_root().join("grammar/ceradoc-adoc.artifact.json"))
        .expect("artifact");
    let handle = ceradoc_engine_new(artifact.as_ptr(), artifact.len());
    assert_ne!(handle, 0, "engine load: {}", last_error());
    assert!(ceradoc_engine_count() >= 1);

    let input = "= Title\n\nhello *world*\n";
    let mut out_len = 0usize;
    let ptr = ceradoc_engine_parse_document(handle, input.as_ptr(), input.len(), &mut out_len);
    assert!(!ptr.is_null(), "parse: {}", last_error());
    let text = unsafe { take_buffer(ptr, out_len) };
    assert!(text.contains("\"model\":\"Document\""), "{text}");
    assert!(text.contains("\"model\":\"Inline::Bold\""), "{text}");

    let mut raw_len = 0usize;
    let raw = ceradoc_engine_parse_shape(
        handle,
        b"document".as_ptr(),
        8,
        input.as_ptr(),
        input.len(),
        &mut raw_len,
    );
    assert!(!raw.is_null(), "raw parse: {}", last_error());
    let raw_text = unsafe { take_buffer(raw, raw_len) };
    assert!(raw_text.contains("\"document\""));

    assert_eq!(ceradoc_engine_free(handle), 1);
    assert_eq!(ceradoc_engine_free(handle), 0);

    let bad = b"{}";
    let bad_handle = ceradoc_engine_new(bad.as_ptr(), bad.len());
    assert_eq!(bad_handle, 0);
    assert!(!last_error().is_empty());
}

#[test]
fn c_abi_compile_artifact() {
    let source =
        fs::read_to_string(repo_root().join("grammar/ceradoc-adoc.parg")).expect("parg source");
    let mut out_len = 0usize;
    let ptr = ceradoc_compile_artifact(
        source.as_ptr(),
        source.len(),
        std::ptr::null(),
        0,
        &mut out_len,
    );
    assert!(!ptr.is_null(), "compile: {}", last_error());
    let text = unsafe { take_buffer(ptr, out_len) };
    assert!(text.contains("\"checksum\""));
    assert!(text.contains("\"semantics_hash\""));
    assert!(text.contains("\"byte_checksum\""));
}

#[test]
fn c_abi_diff_core_reports_the_ruby_change_list() {
    // ceradoc-rs#50: two CoreModel JSON texts in, the report out.
    let artifact = fs::read_to_string(repo_root().join("grammar/ceradoc-adoc.artifact.json"))
        .expect("artifact");
    let handle = ceradoc_engine_new(artifact.as_ptr(), artifact.len());
    assert_ne!(handle, 0, "engine load: {}", last_error());

    let old = b"= Doc\n\n* one\n* two\n";
    let new = b"= Doc\n\n* two\n* one\n* three\n";
    let mut old_len = 0usize;
    let old_ptr = ceradoc_engine_parse_to_core(handle, old.as_ptr(), old.len(), &mut old_len);
    assert!(!old_ptr.is_null(), "parse old: {}", last_error());
    let old_core = unsafe { take_buffer(old_ptr, old_len) };
    let mut new_len = 0usize;
    let new_ptr = ceradoc_engine_parse_to_core(handle, new.as_ptr(), new.len(), &mut new_len);
    assert!(!new_ptr.is_null(), "parse new: {}", last_error());
    let new_core = unsafe { take_buffer(new_ptr, new_len) };
    assert_eq!(ceradoc_engine_free(handle), 1);

    let mut out_len = 0usize;
    let ptr = ceradoc_diff_core(
        old_core.as_ptr(),
        old_core.len(),
        new_core.as_ptr(),
        new_core.len(),
        &mut out_len,
    );
    assert!(!ptr.is_null(), "diff: {}", last_error());
    let report = unsafe { take_buffer(ptr, out_len) };
    let report: serde_json::Value = serde_json::from_str(&report).expect("report json");
    assert_eq!(
        report,
        serde_json::json!({ "changes": [
            { "path": "list_block[1]/list_item[2]", "kind": "moved",
              "element_class": "ListItem", "before": "one", "after": "one",
              "from_path": "list_block[1]/list_item[1]" },
            { "path": "list_block[1]/list_item[3]", "kind": "added",
              "element_class": "ListItem", "after": "three" }
        ]})
    );

    let bad = b"not json";
    let ptr = ceradoc_diff_core(
        bad.as_ptr(),
        bad.len(),
        new_core.as_ptr(),
        new_core.len(),
        &mut out_len,
    );
    assert!(ptr.is_null());
    assert_eq!(out_len, 0);
    assert!(last_error().contains("a core json"), "{}", last_error());
}

#[test]
fn c_abi_odt_and_docx_lanes() {
    use ceradoc::capi::{ceradoc_core_to_docx, ceradoc_docx_to_core, ceradoc_odt_to_core};

    let fixtures = repo_root().join("tests/fixtures");
    let odt = fs::read(fixtures.join("odt_sample.odt")).expect("odt fixture");
    let mut out_len = 0usize;
    let ptr = ceradoc_odt_to_core(odt.as_ptr(), odt.len(), &mut out_len);
    assert!(!ptr.is_null(), "odt: {}", last_error());
    let odt_core = unsafe { take_buffer(ptr, out_len) };
    assert!(odt_core.contains("\"title\":\"ODT Title\""), "{odt_core}");

    let docx = fs::read(fixtures.join("docx_headings.docx")).expect("docx fixture");
    let mut out_len = 0usize;
    let ptr = ceradoc_docx_to_core(docx.as_ptr(), docx.len(), &mut out_len);
    assert!(!ptr.is_null(), "docx: {}", last_error());
    let docx_core = unsafe { take_buffer(ptr, out_len) };
    assert!(docx_core.contains("\"title\":\"Test Document\""), "{docx_core}");

    let mut out_len = 0usize;
    let bytes_ptr =
        ceradoc_core_to_docx(docx_core.as_ptr(), docx_core.len(), &mut out_len);
    assert!(!bytes_ptr.is_null(), "core_to_docx: {}", last_error());
    let bytes = unsafe {
        let slice = std::slice::from_raw_parts(bytes_ptr, out_len).to_vec();
        ceradoc_string_free(bytes_ptr, out_len);
        slice
    };
    assert_eq!(&bytes[..4], b"PK\x03\x04");
    let mut reparsed_len = 0usize;
    let reparsed = ceradoc_docx_to_core(bytes.as_ptr(), bytes.len(), &mut reparsed_len);
    assert!(!reparsed.is_null(), "reparse: {}", last_error());
    let _ = unsafe { take_buffer(reparsed, reparsed_len) };

    let bad = b"not a zip";
    let mut bad_len = 0usize;
    let null = ceradoc_odt_to_core(bad.as_ptr(), bad.len(), &mut bad_len);
    assert!(null.is_null());
    assert!(!last_error().is_empty());
}

#[cfg(feature = "lml")]
#[test]
fn c_abi_lml_lane_replays_the_shared_fixture() {
    use ceradoc::capi::{
        ceradoc_lml_describe, ceradoc_lml_fill, ceradoc_lml_import, ceradoc_lml_materialize,
        ceradoc_lml_validate,
    };

    let fixture: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(repo_root().join("tests/fixtures/lml_import.json")).expect("fixture"),
    )
    .expect("fixture json");
    let lml = fixture["lml"].as_str().expect("lml");
    let class = fixture["class_name"].as_str().expect("class");

    let mut out_len = 0usize;
    let ptr = ceradoc_lml_import(lml.as_ptr(), lml.len(), &mut out_len);
    assert!(!ptr.is_null(), "lml_import: {}", last_error());
    let import = unsafe { take_buffer(ptr, out_len) };
    let import_value: serde_json::Value = serde_json::from_str(&import).expect("import json");
    assert_eq!(import_value, fixture["import"]);

    let ptr = ceradoc_lml_describe(
        import.as_ptr(),
        import.len(),
        class.as_ptr(),
        class.len(),
        &mut out_len,
    );
    assert!(!ptr.is_null(), "lml_describe: {}", last_error());
    let describe = unsafe { take_buffer(ptr, out_len) };
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&describe).expect("describe json"),
        fixture["describe"]
    );

    let data = fixture["data"].to_string();
    let ptr = ceradoc_lml_fill(
        import.as_ptr(),
        import.len(),
        class.as_ptr(),
        class.len(),
        data.as_ptr(),
        data.len(),
        &mut out_len,
    );
    assert!(!ptr.is_null(), "lml_fill: {}", last_error());
    let fill = unsafe { take_buffer(ptr, out_len) };
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&fill).expect("fill json"),
        fixture["fill"]
    );

    let format = "xml";
    let ptr = ceradoc_lml_materialize(
        import.as_ptr(),
        import.len(),
        class.as_ptr(),
        class.len(),
        data.as_ptr(),
        data.len(),
        format.as_ptr(),
        format.len(),
        &mut out_len,
    );
    assert!(!ptr.is_null(), "lml_materialize: {}", last_error());
    assert_eq!(
        unsafe { take_buffer(ptr, out_len) },
        fixture["materialize"]["xml"].as_str().expect("xml fixture")
    );

    let invalid = r#"{"kiln":"Noborigama"}"#;
    let ptr = ceradoc_lml_validate(
        import.as_ptr(),
        import.len(),
        class.as_ptr(),
        class.len(),
        invalid.as_ptr(),
        invalid.len(),
        &mut out_len,
    );
    assert!(!ptr.is_null(), "lml_validate: {}", last_error());
    let diagnostics: serde_json::Value =
        serde_json::from_str(&unsafe { take_buffer(ptr, out_len) }).expect("diagnostics json");
    assert_eq!(diagnostics[0]["code"], "required_attribute");
}
