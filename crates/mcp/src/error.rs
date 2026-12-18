use serde_json::{Value, json};
use std::io;

#[derive(Debug)]
pub struct Error {
    code: &'static str,
    message: String,
}

pub type Result<T> = std::result::Result<T, Error>;

impl Error {
    pub fn error_code(&self) -> &'static str {
        self.code
    }

    pub fn invalid(message: impl Into<String>) -> Self {
        Self {
            code: "invalid_request",
            message: message.into(),
        }
    }

    pub fn denied(message: impl Into<String>) -> Self {
        Self {
            code: "capability_denied",
            message: message.into(),
        }
    }

    pub fn code(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    pub fn json(self) -> Value {
        json!({ "_tag": "OrchestratorMcpFailure", "code": self.code, "message": self.message })
    }

    pub fn into_message(self) -> String {
        self.message
    }
}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        let code = match error.kind() {
            io::ErrorKind::InvalidInput
            | io::ErrorKind::NotFound
            | io::ErrorKind::AlreadyExists
            | io::ErrorKind::WouldBlock => "invalid_request",
            io::ErrorKind::PermissionDenied => "capability_denied",
            _ => "orchestration_error",
        };
        Self {
            code,
            message: error.to_string(),
        }
    }
}
