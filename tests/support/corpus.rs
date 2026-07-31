//! Parser for `tests/corpus/*.toml`.
//!
//! A deliberately small hand-rolled subset (arrays, strings, ints, bools) so the
//! corpus needs no dev-dependency and can be `include_str!`d into the wasm test
//! binary as easily as read on the host.

#![allow(dead_code)]

use std::collections::BTreeMap;

/// One match, as capture-group spans.
pub type Spans = Vec<Option<(usize, usize)>>;

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Str(String),
    Int(i64),
    Bool(bool),
    Array(Vec<Value>),
}

impl Value {
    pub fn as_str(&self) -> &str {
        match self {
            Value::Str(s) => s,
            other => panic!("expected a string, got {:?}", other),
        }
    }

    pub fn as_int(&self) -> i64 {
        match self {
            Value::Int(i) => *i,
            other => panic!("expected an integer, got {:?}", other),
        }
    }

    pub fn as_bool(&self) -> bool {
        match self {
            Value::Bool(b) => *b,
            other => panic!("expected a boolean, got {:?}", other),
        }
    }

    pub fn as_array(&self) -> &[Value] {
        match self {
            Value::Array(a) => a,
            other => panic!("expected an array, got {:?}", other),
        }
    }

    /// `[start, end]`, where `[-1, -1]` means "did not participate".
    pub fn as_span(&self) -> Option<(usize, usize)> {
        let pair = self.as_array();
        let (s, e) = (pair[0].as_int(), pair[1].as_int());
        if s < 0 {
            None
        } else {
            Some((s as usize, e as usize))
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Case {
    pub fields: BTreeMap<String, Value>,
}

impl Case {
    pub fn name(&self) -> &str {
        self.fields
            .get("name")
            .expect("every case needs a name")
            .as_str()
    }

    pub fn get(&self, key: &str) -> Option<&Value> {
        self.fields.get(key)
    }

    pub fn flag(&self, key: &str) -> bool {
        self.fields.get(key).map(|v| v.as_bool()).unwrap_or(false)
    }

    pub fn matches(&self) -> Vec<(usize, usize)> {
        self.fields
            .get("matches")
            .expect("every case needs `matches`")
            .as_array()
            .iter()
            .map(|v| v.as_span().expect("a whole-match span is never absent"))
            .collect()
    }

    pub fn captures(&self) -> Option<Vec<Spans>> {
        Some(
            self.fields
                .get("captures")?
                .as_array()
                .iter()
                .map(|m| m.as_array().iter().map(|g| g.as_span()).collect())
                .collect(),
        )
    }
}

pub fn parse(text: &str) -> Vec<Case> {
    let mut cases: Vec<Case> = Vec::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line == "[[test]]" {
            cases.push(Case::default());
            continue;
        }
        let (key, rest) = line
            .split_once('=')
            .unwrap_or_else(|| panic!("unparseable corpus line: {:?}", raw));
        let value = parse_value(rest.trim());
        cases
            .last_mut()
            .expect("a key before any [[test]] header")
            .fields
            .insert(key.trim().to_string(), value);
    }
    cases
}

fn parse_value(s: &str) -> Value {
    let s = s.trim();
    match s.as_bytes().first() {
        Some(b'[') => {
            let inner = &s[1..s.rfind(']').expect("unterminated array")];
            Value::Array(
                split_top_level(inner)
                    .iter()
                    .map(|p| parse_value(p))
                    .collect(),
            )
        }
        Some(b'\'') => Value::Str(s[1..s.len() - 1].to_string()),
        Some(b'"') => Value::Str(unescape(&s[1..s.len() - 1])),
        _ if s == "true" => Value::Bool(true),
        _ if s == "false" => Value::Bool(false),
        _ => Value::Int(s.parse().unwrap_or_else(|_| panic!("bad value {:?}", s))),
    }
}

/// Splits on commas that are not inside a nested array or a string.
fn split_top_level(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut depth = 0usize;
    let mut quote: Option<char> = None;
    let mut current = String::new();
    let mut escaped = false;
    for c in s.chars() {
        if let Some(q) = quote {
            current.push(c);
            if escaped {
                escaped = false;
            } else if c == '\\' && q == '"' {
                escaped = true;
            } else if c == q {
                quote = None;
            }
            continue;
        }
        match c {
            '\'' | '"' => {
                quote = Some(c);
                current.push(c);
            }
            '[' => {
                depth += 1;
                current.push(c);
            }
            ']' => {
                depth -= 1;
                current.push(c);
            }
            ',' if depth == 0 => {
                if !current.trim().is_empty() {
                    out.push(current.trim().to_string());
                }
                current.clear();
            }
            _ => current.push(c),
        }
    }
    if !current.trim().is_empty() {
        out.push(current.trim().to_string());
    }
    out
}

fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('t') => out.push('\t'),
            Some('\\') => out.push('\\'),
            Some('"') => out.push('"'),
            Some('u') => {
                let hex: String = chars.by_ref().take(4).collect();
                let n = u32::from_str_radix(&hex, 16).expect("bad \\u escape");
                out.push(char::from_u32(n).expect("bad scalar value"));
            }
            Some(other) => panic!("unsupported escape \\{}", other),
            None => panic!("trailing backslash"),
        }
    }
    out
}
