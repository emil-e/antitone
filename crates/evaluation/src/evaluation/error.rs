use std::{fmt, sync::Arc};

#[derive(Clone, Debug, PartialEq)]
pub enum Error {
    InvalidParameter(&'static str),
    /// A valid calculation description needs a smaller execution unit or more resources.
    EvaluationLimit(&'static str),
    Gpu(String),
    GpuOutOfMemory(String),
    Cancelled,
    Dependency(DependencyFailure),
}

/// An error owned by a supplied operation, source, or output consumer. Sharing
/// the error lets independent waiters receive the same failure without requiring
/// the evaluator to classify or recreate it.
#[derive(Clone, Debug)]
pub struct DependencyFailure(Arc<dyn std::error::Error + Send + Sync>);

impl DependencyFailure {
    pub fn new(cause: impl std::error::Error + Send + Sync + 'static) -> Self {
        Self(Arc::new(cause))
    }

    pub fn cause(&self) -> &(dyn std::error::Error + Send + Sync + 'static) {
        self.0.as_ref()
    }
}

impl PartialEq for DependencyFailure {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidParameter(reason) => write!(f, "Invalid parameter: {reason}"),
            Self::EvaluationLimit(reason) => write!(f, "Evaluation limit: {reason}"),
            Self::Gpu(message) => write!(f, "GPU processing: {message}"),
            Self::GpuOutOfMemory(message) => write!(f, "Not enough graphics memory: {message}"),
            Self::Cancelled => f.write_str("Operation cancelled"),
            Self::Dependency(failure) => fmt::Display::fmt(failure.cause(), f),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Dependency(failure) => Some(failure.cause()),
            _ => None,
        }
    }
}

impl From<antitone_gpu::allocation::Error> for Error {
    fn from(error: antitone_gpu::allocation::Error) -> Self {
        match error {
            antitone_gpu::allocation::Error::OutOfMemory(details) => Self::GpuOutOfMemory(details),
            antitone_gpu::allocation::Error::Failed(details) => Self::Gpu(details),
        }
    }
}
