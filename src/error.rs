use crate::Tool;
use std::path::PathBuf;

/// Why a job did not produce a result. Messages are written for the caller of a job, human or AI,
/// and say what to change where that is known.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    #[error("{tool} is not available ({searched})")]
    ToolMissing { tool: Tool, searched: String },

    #[error("invalid request: {0}")]
    InvalidRequest(String),

    #[error("output {0:?} already exists; choose another name or allow overwriting")]
    OutputExists(String),

    #[error("{tool} finished without an error but did not write {name:?}")]
    OutputMissing { tool: Tool, name: String },

    /// The tool ran and reported a failure.
    #[error("{tool} failed ({status}): {message}{}", hint.as_deref().map(|h| format!("\nhint: {h}")).unwrap_or_default())]
    ToolFailed {
        tool: Tool,
        /// For example `exit code 1`.
        status: String,
        /// The end of the tool's own messages.
        message: String,
        hint: Option<String>,
    },

    /// A web page did not open, or its scripts failed.
    #[error("{message}{}", hint.as_deref().map(|h| format!("\nhint: {h}")).unwrap_or_default())]
    PageFailed {
        message: String,
        hint: Option<String>,
    },

    /// A document is locked, damaged or of an unknown kind.
    #[error("{message}{}", hint.as_deref().map(|h| format!("\nhint: {h}")).unwrap_or_default())]
    DocumentUnreadable {
        message: String,
        hint: Option<String>,
    },

    #[error("cancelled")]
    Cancelled,

    #[error("stopped after the time limit of {0:?}")]
    TimedOut(std::time::Duration),

    #[error("this system cannot confine tools yet; the job must allow running unconfined")]
    ConfinementUnavailable,

    #[error("unexpected answer from {tool}: {detail}")]
    UnexpectedAnswer { tool: Tool, detail: String },

    #[error("{action} {path:?}: {source}")]
    Io {
        action: &'static str,
        path: PathBuf,
        source: std::io::Error,
    },
}

impl Error {
    pub(crate) fn io(
        action: &'static str,
        path: impl Into<PathBuf>,
    ) -> impl FnOnce(std::io::Error) -> Error {
        let path = path.into();
        move |source| Error::Io {
            action,
            path,
            source,
        }
    }
}
