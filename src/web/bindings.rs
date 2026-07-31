//! The JS surface the runtime consumes.
//!
//! Deliberately tiny (DESIGN.md 6.1): the host `RegExp` constructor, `exec`,
//! `lastIndex`, and the `d`-flag `indices` array. Two things `js-sys` does not
//! give us directly are declared here -- a constructor that reports a
//! `SyntaxError` instead of trapping, and an `exec` that takes an already-built
//! `JsString` so iteration does not re-copy the haystack on every step.

use js_sys::{Array, JsString, Reflect};
use wasm_bindgen::prelude::*;

#[wasm_bindgen]
extern "C" {
    /// `RegExp`, with a fallible constructor.
    ///
    /// An engine below the `v`-flag baseline throws here rather than
    /// mis-matching later, which is what turns "weird SyntaxError in
    /// production" into an actionable `Regex::new` error (DESIGN.md 7.6).
    #[wasm_bindgen(extends = js_sys::RegExp, js_name = RegExp, typescript_type = "RegExp")]
    #[derive(Clone, Debug)]
    pub type CheckedRegExp;

    #[wasm_bindgen(constructor, js_class = "RegExp", catch)]
    pub fn new(source: &str, flags: &str) -> Result<CheckedRegExp, JsValue>;

    /// `exec`, taking the haystack as a `JsString` we can hold onto.
    #[wasm_bindgen(method, js_class = "RegExp", js_name = exec)]
    pub fn exec_str(this: &CheckedRegExp, text: &JsString) -> Option<Array>;

    #[wasm_bindgen(method, getter, js_class = "RegExp", js_name = lastIndex)]
    pub fn last_index(this: &CheckedRegExp) -> u32;

    #[wasm_bindgen(method, setter, js_class = "RegExp", js_name = lastIndex)]
    pub fn set_last_index(this: &CheckedRegExp, index: u32);
}

/// The `indices` array of an `exec` result (the `d` flag).
///
/// Element `i` is either `undefined` (the group did not participate) or a
/// two-element array of UTF-16 code-unit offsets.
pub fn indices(result: &Array) -> Option<Array> {
    Reflect::get(result, &JsValue::from_str("indices"))
        .ok()
        .and_then(|v| v.dyn_into::<Array>().ok())
}

/// Reads one `[start, end]` pair out of an `indices` array.
pub fn index_pair(indices: &Array, group: u32) -> Option<(usize, usize)> {
    let entry = indices.get(group);
    if entry.is_undefined() || entry.is_null() {
        return None;
    }
    let pair: Array = entry.dyn_into().ok()?;
    let start = pair.get(0).as_f64()? as usize;
    let end = pair.get(1).as_f64()? as usize;
    Some((start, end))
}

/// Renders a thrown value for an error message.
pub fn describe_exception(err: &JsValue) -> alloc::string::String {
    use alloc::string::ToString;
    err.as_string()
        .or_else(|| {
            Reflect::get(err, &JsValue::from_str("message"))
                .ok()
                .and_then(|m| m.as_string())
        })
        .unwrap_or_else(|| JsString::from(err.clone()).as_string().unwrap_or_default())
        .to_string()
}
