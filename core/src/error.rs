use std::fmt;

/// Error codes shared by the Core, the management API and ACP components.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorCode {
    BadRequest,
    Unauthorized,
    UnknownCapability,
    InvalidInput,
    NotReady,
    Internal,
    Timeout,
    Crashed,
    Unavailable,
    ResourceExhausted,
    NotFound,
    Conflict,
    Incompatible,
}

impl ErrorCode {
    pub fn as_str(self) -> &'static str {
        match self {
            ErrorCode::BadRequest => "BAD_REQUEST",
            ErrorCode::Unauthorized => "UNAUTHORIZED",
            ErrorCode::UnknownCapability => "UNKNOWN_CAPABILITY",
            ErrorCode::InvalidInput => "INVALID_INPUT",
            ErrorCode::NotReady => "NOT_READY",
            ErrorCode::Internal => "INTERNAL",
            ErrorCode::Timeout => "TIMEOUT",
            ErrorCode::Crashed => "CRASHED",
            ErrorCode::Unavailable => "UNAVAILABLE",
            ErrorCode::ResourceExhausted => "RESOURCE_EXHAUSTED",
            ErrorCode::NotFound => "NOT_FOUND",
            ErrorCode::Conflict => "CONFLICT",
            ErrorCode::Incompatible => "INCOMPATIBLE",
        }
    }

    pub fn from_wire(code: &str) -> ErrorCode {
        match code {
            "BAD_REQUEST" => ErrorCode::BadRequest,
            "UNAUTHORIZED" => ErrorCode::Unauthorized,
            "UNKNOWN_CAPABILITY" => ErrorCode::UnknownCapability,
            "INVALID_INPUT" => ErrorCode::InvalidInput,
            "NOT_READY" => ErrorCode::NotReady,
            "TIMEOUT" => ErrorCode::Timeout,
            "CRASHED" => ErrorCode::Crashed,
            "UNAVAILABLE" => ErrorCode::Unavailable,
            "RESOURCE_EXHAUSTED" => ErrorCode::ResourceExhausted,
            "NOT_FOUND" => ErrorCode::NotFound,
            "CONFLICT" => ErrorCode::Conflict,
            "INCOMPATIBLE" => ErrorCode::Incompatible,
            _ => ErrorCode::Internal,
        }
    }

    /// HTTP status used by the management API.
    pub fn http_status(self) -> u16 {
        match self {
            ErrorCode::BadRequest | ErrorCode::InvalidInput => 400,
            ErrorCode::Unauthorized => 401,
            ErrorCode::NotFound | ErrorCode::UnknownCapability => 404,
            ErrorCode::Conflict | ErrorCode::Incompatible => 409,
            ErrorCode::Timeout => 504,
            ErrorCode::NotReady | ErrorCode::Unavailable | ErrorCode::ResourceExhausted => 503,
            ErrorCode::Crashed | ErrorCode::Internal => 500,
        }
    }
}

#[derive(Debug, Clone)]
pub struct CoreError {
    pub code: ErrorCode,
    pub message: String,
}

impl CoreError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        CoreError { code, message: message.into() }
    }

    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({ "code": self.code.as_str(), "message": self.message })
    }
}

impl fmt::Display for CoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code.as_str(), self.message)
    }
}

impl std::error::Error for CoreError {}

impl From<std::io::Error> for CoreError {
    fn from(e: std::io::Error) -> Self {
        CoreError::new(ErrorCode::Internal, format!("io: {e}"))
    }
}

pub type Result<T> = std::result::Result<T, CoreError>;

/// Shorthand constructor used throughout the crate.
pub fn err<T>(code: ErrorCode, message: impl Into<String>) -> Result<T> {
    Err(CoreError::new(code, message))
}
