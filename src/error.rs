//! Structured application errors.

use std::fmt;

pub type Result<T> = std::result::Result<T, AppError>;

#[derive(Debug)]
pub enum AppError {
    /// Win32 or COM API failure with call-site context.
    Windows {
        context: &'static str,
        source: windows::core::Error,
    },
    /// Generic structured error message.
    Message {
        context: &'static str,
        detail: String,
    },
}

impl AppError {
    pub fn win32(context: &'static str, source: windows::core::Error) -> Self {
        Self::Windows { context, source }
    }

    pub fn last_win32(context: &'static str) -> Self {
        Self::Windows {
            context,
            source: windows::core::Error::from_thread(),
        }
    }

    pub fn message(context: &'static str, detail: impl Into<String>) -> Self {
        Self::Message {
            context,
            detail: detail.into(),
        }
    }

    pub fn hresult(&self) -> Option<windows::core::HRESULT> {
        match self {
            Self::Windows { source, .. } => Some(source.code()),
            Self::Message { .. } => None,
        }
    }
}

impl fmt::Display for AppError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Windows { context, source } => {
                write!(f, "{context}: {source} (0x{:08X})", source.code().0 as u32)
            }
            Self::Message { context, detail } => write!(f, "{context}: {detail}"),
        }
    }
}

impl std::error::Error for AppError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Windows { source, .. } => Some(source),
            Self::Message { .. } => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn message_error_formats_with_context() {
        let err = AppError::message("window setup", "invalid dimensions");
        assert_eq!(err.to_string(), "window setup: invalid dimensions");
    }
}
