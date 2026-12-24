use js_sys::{Array, JsString, Reflect};
use wasm_bindgen::prelude::*;

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(extends = js_sys::RegExp, js_name = RegExp, typescript_type = "RegExp")]
    #[derive(Clone, Debug)]
    pub type CheckedRegExp;

    #[wasm_bindgen(constructor, js_class = "RegExp", catch)]
    pub fn new(source: &str, flags: &str) -> Result<CheckedRegExp, JsValue>;

    #[wasm_bindgen(method, js_class = "RegExp", js_name = exec)]
    pub fn exec_str(this: &CheckedRegExp, text: &JsString) -> Option<Array>;

    #[wasm_bindgen(method, setter, js_class = "RegExp", js_name = lastIndex)]
    pub fn set_last_index(this: &CheckedRegExp, index: u32);
}

pub fn indices(result: &Array) -> Option<Array> {
    Reflect::get(result, &JsValue::from_str("indices"))
        .ok()
        .and_then(|v| v.dyn_into::<Array>().ok())
}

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
