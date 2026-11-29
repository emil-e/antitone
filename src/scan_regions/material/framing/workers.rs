//! Ordered, preparation-local execution for independent photo work.
use rayon::prelude::*;

pub(crate) struct SpatialWorkers(Option<rayon::ThreadPool>);

impl SpatialWorkers {
    pub(crate) fn new(photos: usize) -> Self {
        let limit = std::thread::available_parallelism().map_or(1, |n| n.get().div_ceil(2).min(4));
        Self::with_limit(photos.min(limit))
    }

    pub(super) fn with_limit(workers: usize) -> Self {
        let pool = if workers > 1 {
            match rayon::ThreadPoolBuilder::new()
                .num_threads(workers)
                .thread_name(|index| format!("spatial-photo-{index}"))
                .build()
            {
                Ok(pool) => Some(pool),
                Err(error) => {
                    log::warn!(error:?; "could not start spatial workers; using serial preparation");
                    None
                }
            }
        } else {
            None
        };
        Self(pool)
    }

    pub(crate) fn map<I, T, U, E>(
        &self,
        items: I,
        task: impl Fn(T) -> Result<U, E> + Sync + Send,
    ) -> Result<Vec<U>, E>
    where
        I: IntoIterator<Item = T> + IntoParallelIterator<Item = T> + Send,
        <I as IntoParallelIterator>::Iter: IndexedParallelIterator,
        T: Send,
        U: Send,
        E: Send,
    {
        if let Some(pool) = &self.0 {
            // Collect successes and failures in the same order as the serial path.
            let results: Vec<_> = pool.install(|| items.into_par_iter().map(task).collect());
            results.into_iter().collect()
        } else {
            items.into_iter().map(task).collect()
        }
    }
}
