//! Translate failures at the boundary between the evaluator and its consumers.

use crate::{Error, evaluation};

impl From<evaluation::Error> for Error {
    fn from(error: evaluation::Error) -> Self {
        use evaluation::Error as Eval;
        match error {
            Eval::InvalidParameter(reason) => Self::InvalidParameter(reason),
            Eval::EvaluationLimit(reason) => Self::EvaluationLimit(reason),
            Eval::Gpu(message) => Self::Gpu(message),
            Eval::GpuOutOfMemory(message) => Self::GpuOutOfMemory(message),
            Eval::Cancelled => Self::Cancelled,
            Eval::Dependency(failure) => {
                if let Some(error) = failure.cause().downcast_ref::<Self>() {
                    error.clone()
                } else {
                    Self::EvaluationDependency(failure)
                }
            }
        }
    }
}

impl From<Error> for evaluation::Error {
    fn from(error: Error) -> Self {
        match error {
            Error::InvalidParameter(reason) => Self::InvalidParameter(reason),
            Error::EvaluationLimit(reason) => Self::EvaluationLimit(reason),
            Error::Gpu(message) => Self::Gpu(message),
            Error::GpuOutOfMemory(message) => Self::GpuOutOfMemory(message),
            Error::Cancelled => Self::Cancelled,
            Error::EvaluationDependency(failure) => Self::Dependency(failure),
            owned => Self::Dependency(evaluation::DependencyFailure::new(owned)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boundaries_preserve_cancellation_limits_and_native_failure_category() {
        for original in [
            Error::InvalidParameter("bad source coordinates"),
            Error::EvaluationLimit("unit exceeds device limits"),
            Error::Gpu("device lost".into()),
            Error::GpuOutOfMemory("allocation rejected".into()),
            Error::Cancelled,
            Error::Raw("lease failed".into()),
            Error::Export("stop before publication".into()),
        ] {
            let lowered = evaluation::Error::from(original.clone());
            assert_eq!(lowered.to_string(), original.to_string());
            assert_eq!(Error::from(lowered), original);
        }
    }

    #[test]
    fn unrelated_dependencies_keep_their_cause() {
        use std::error::Error as _;

        let original = evaluation::Error::Dependency(evaluation::DependencyFailure::new(
            std::io::Error::new(std::io::ErrorKind::PermissionDenied, "read refused"),
        ));
        let error = Error::from(original.clone());
        let cause = error
            .source()
            .unwrap()
            .downcast_ref::<std::io::Error>()
            .unwrap();
        assert_eq!(cause.kind(), std::io::ErrorKind::PermissionDenied);
        assert_eq!(evaluation::Error::from(error), original);
    }
}
