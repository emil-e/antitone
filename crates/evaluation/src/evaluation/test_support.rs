mod block_mean;
pub(super) use block_mean::{block_mean, owned_block_mean, striped_mean};
mod partitioned;
pub(super) use partitioned::partitioned;
mod shift_cells;
pub(super) use shift_cells::shift_cells;
