use serde::Serialize;

/// Error sent to the frontend. `code` is stable and drives UI flows
/// (e.g. HOST_KEY_UNKNOWN opens the trust dialog, NEED_SECRET asks for a password).
#[derive(Debug, Clone, Serialize)]
pub struct AppError {
    pub code: &'static str,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<serde_json::Value>,
}

pub type Result<T> = std::result::Result<T, AppError>;

impl AppError {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self { code, message: message.into(), detail: None }
    }

    pub fn other(message: impl Into<String>) -> Self {
        Self::new("ERROR", message)
    }

    pub fn with_detail(mut self, detail: serde_json::Value) -> Self {
        self.detail = Some(detail);
        self
    }

    /// Errors that mean the SSH connection itself is broken (as opposed to an
    /// SFTP error like "no such file"), so a reconnect may fix them.
    pub fn is_transport(&self) -> bool {
        self.code == "SESSION"
    }
}

impl std::fmt::Display for AppError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message)
    }
}

impl From<std::io::Error> for AppError {
    fn from(e: std::io::Error) -> Self {
        Self::new("IO", e.to_string())
    }
}

impl From<ssh2::Error> for AppError {
    fn from(e: ssh2::Error) -> Self {
        let code = match e.code() {
            ssh2::ErrorCode::Session(_) => "SESSION",
            ssh2::ErrorCode::SFTP(_) => "SFTP",
        };
        Self::new(code, e.message().to_string())
    }
}
