//! A draw may use completed compiler results, but must never initialize or wait for one.
use super::{DependencyFailure, Error};
use std::{
    collections::HashMap,
    hash::Hash,
    sync::{Arc, Mutex, OnceLock},
};

#[derive(Clone, Copy, Default)]
pub(super) enum Compilation {
    Cached,
    #[default]
    Allow,
}

impl Compilation {
    pub(super) fn entry<K: Eq + Hash, V: Default>(
        self,
        entries: &Mutex<HashMap<K, Arc<V>>>,
        key: K,
    ) -> Result<Arc<V>, Error> {
        let mut entries = entries.lock().unwrap();
        match self {
            Self::Cached => entries.get(&key).cloned().ok_or_else(Self::missing),
            Self::Allow => Ok(entries.entry(key).or_default().clone()),
        }
    }

    pub(super) fn resolve<T>(
        self,
        entry: &OnceLock<Result<T, Error>>,
        build: impl FnOnce() -> Result<T, Error>,
    ) -> Result<&T, Error> {
        let result = match self {
            Self::Cached => entry.get().ok_or_else(Self::missing)?,
            Self::Allow => entry.get_or_init(build),
        };
        result.as_ref().map_err(Clone::clone)
    }

    pub(super) fn missing() -> Error {
        Error::Dependency(DependencyFailure::new(CompilerRequired))
    }

    pub(super) fn required(error: &Error) -> bool {
        matches!(error, Error::Dependency(failure) if failure.cause().is::<CompilerRequired>())
    }
}

// Lowering goes through operation callbacks returning evaluation errors. Preserve this
// dependency through those callbacks: a capacity error would instead change fusion.
#[derive(Debug)]
struct CompilerRequired;

impl std::fmt::Display for CompilerRequired {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("shader compilation required")
    }
}
impl std::error::Error for CompilerRequired {}
