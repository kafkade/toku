/// Why a metadata request failed. The variants separate what the app tells the user: offline,
/// slow, not found, or a provider problem.
#[derive(Debug, thiserror::Error)]
pub enum MetaError {
    /// The network is unavailable (no connection, DNS, TLS, or the transfer broke off).
    #[error("network unavailable: {0}")]
    Unavailable(String),

    /// The request took too long.
    #[error("the request to Open Library timed out")]
    TimedOut,

    /// The book (ISBN or edition) isn't in Open Library.
    #[error("not found in Open Library: {0}")]
    NotFound(String),

    /// Open Library answered with an error status (for example 429 when throttled, or 5xx).
    #[error("Open Library returned HTTP {status}{}", retry_after.map(|s| format!(" (retry after {s} s)")).unwrap_or_default())]
    Provider {
        status: u16,
        retry_after: Option<u64>,
    },

    /// The response wasn't in the expected format.
    #[error("unexpected response from Open Library: {0}")]
    Parse(String),

    /// The request couldn't be built (for example an invalid ISBN or key).
    #[error("{0}")]
    InvalidInput(String),

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

impl MetaError {
    /// Classify a transport-level `reqwest` error.
    pub(crate) fn from_transport(e: reqwest::Error) -> Self {
        if e.is_timeout() {
            MetaError::TimedOut
        } else if e.is_decode() {
            MetaError::Parse(e.to_string())
        } else if let Some(status) = e.status() {
            MetaError::Provider {
                status: status.as_u16(),
                retry_after: None,
            }
        } else {
            // Connect, DNS, TLS, redirect loop, or a body that broke off mid-transfer.
            MetaError::Unavailable(e.to_string())
        }
    }
}
