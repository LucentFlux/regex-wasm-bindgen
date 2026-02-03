use std::fmt;

#[derive(Clone, Debug)]
pub struct Error {
    kind: ErrorKind,
    #[allow(dead_code)]
    pattern: String,
    #[allow(dead_code)]
    message: String,
}

#[derive(Clone, Debug)]
#[allow(dead_code)]
enum ErrorKind {
    Syntax,
    CompiledTooBig(usize),
}

#[allow(dead_code)]
impl Error {
    pub(crate) fn syntax(pattern: &str, message: String) -> Self {
        Error {
            kind: ErrorKind::Syntax,
            pattern: pattern.to_string(),
            message,
        }
    }

    pub(crate) fn compiled_too_big(pattern: &str, limit: usize) -> Self {
        Error {
            kind: ErrorKind::CompiledTooBig(limit),
            pattern: pattern.to_string(),
            message: format!("compiled regex exceeds size limit of {} bytes", limit),
        }
    }
}

impl std::error::Error for Error {}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.kind {
            ErrorKind::Syntax => {
                write!(f, "regex parse error:\n    {}\n\n{}", self.pattern, self.message)
            }
            ErrorKind::CompiledTooBig(limit) => {
                write!(f, "compiled regex exceeds size limit of {} bytes", limit)
            }
        }
    }
}
