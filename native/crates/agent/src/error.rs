use serde_json::{Value, json};
use std::fmt;

/// A client-safe error. Never pass private exception text or credentials here.
#[derive(Debug)]
pub struct ApiError {
    status: u16,
    message: String,
    code: Option<String>,
    companion: bool,
}

impl ApiError {
    pub fn status(&self) -> u16 {
        self.status
    }

    pub fn code(&self) -> Option<&str> {
        self.code.as_deref()
    }

    pub fn bad_request(message: impl Into<String>) -> Self {
        Self::new(400, message)
    }
    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new(404, message)
    }
    pub fn conflict(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: Some(code.into()),
            ..Self::new(409, message)
        }
    }
    pub fn companion(code: impl Into<String>) -> Self {
        Self {
            companion: true,
            code: Some(code.into()),
            ..Self::new(400, "invalid companion query")
        }
    }
    pub fn unavailable(message: impl Into<String>) -> Self {
        Self::new(503, message)
    }

    fn new(status: u16, message: impl Into<String>) -> Self {
        Self {
            status,
            message: message.into(),
            code: None,
            companion: false,
        }
    }
}

impl fmt::Display for ApiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for ApiError {}

#[derive(Clone)]
pub(crate) struct Reply(pub u16, pub Value);

impl Reply {
    pub fn error(status: u16, message: &str) -> Self {
        Self(status, json!({"error": message}))
    }

    pub fn internal() -> Self {
        Self::error(500, "collector request failed")
    }

    pub fn backend_error(error: &anyhow::Error, companion: bool) -> Self {
        let safe = error.downcast_ref::<ApiError>();
        if companion {
            let code = safe.filter(|e| e.companion).and_then(|e| e.code.as_deref());
            return Self(
                if code.is_some() { 400 } else { 500 },
                json!({"schema_version":1,"error_code":code.unwrap_or("query_failed")}),
            );
        }
        let Some(err) = safe else {
            return Self::internal();
        };
        let mut value = json!({"error":err.message});
        if let Some(code) = &err.code {
            value["code"] = json!(code);
        }
        Self(err.status, value)
    }
}
