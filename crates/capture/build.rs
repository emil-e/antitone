#[path = "../../native/build_support/openmp_link.rs"]
mod openmp_link;

fn main() {
    openmp_link::link_raw_runtime();
}
