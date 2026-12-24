//! WASM bindings for the mock engine.
//!
//! This crate provides WASM-safe bindings to the `mock-core` engine,
//! allowing it to be used in browser and Node.js environments.

mod engine;
mod error;

pub use engine::WasmMockEngine;
pub use error::WasmError;

use mock_config::parse_and_validate;
use wasm_bindgen::prelude::*;

/// Validates a JSON config string.
///
/// Returns a JSON string with `ok: true` on success, or `ok: false` with
/// an `error` field containing the validation message on failure.
#[wasm_bindgen]
pub fn validate_config(config_json: &str) -> String {
    match parse_and_validate(config_json) {
        Ok(_) => r#"{"ok":true}"#.to_string(),
        Err(e) => serde_json::json!({
            "ok": false,
            "error": e.to_string()
        })
        .to_string(),
    }
}

#[cfg(all(test, target_arch = "wasm32"))]
mod wasm_tests {
    use super::*;
    #[wasm_bindgen_test::wasm_bindgen_test]
    fn exported_api_handles_configuration_and_decisions() {
        let config = r#"{"version":1,"server":{},"routes":[],"unmatched":{"action":{"type":"forward","upstream":"https://example.org","response_transforms":[{"type":"set_status","status":201}]}}}"#;
        assert_eq!(validate_config(config), r#"{"ok":true}"#);
        let engine = WasmMockEngine::new(config).unwrap();
        let result = engine
            .decide(r#"{"method":"GET","path":"/abc","headers":[],"query":[],"body":"empty"}"#)
            .unwrap();
        let decision: serde_json::Value = serde_json::from_str(&result).unwrap();
        let plan = &decision["Forward"]["plan"];
        assert_eq!(plan["url"], "https://example.org/abc");
        let transformed = engine
            .transform_response(
                &plan["context"].to_string(),
                r#"{"status":200,"headers":[],"body":"empty"}"#,
            )
            .unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&transformed).unwrap()["status"],
            201
        );
    }
}
