//! File-export adapter for codec-independent original-sample execution.
#[cfg(test)]
pub(super) use super::authored_area as write;
use super::*;
use crate::rendering::execution::{self, SampleEncoding};

pub(super) fn sample_encoding(plan: Plan) -> SampleEncoding {
    match (plan.target(), plan.format().layout()) {
        (RenderTarget::Display(target), Layout::Rgb8) => SampleEncoding::Rgb8(target),
        (RenderTarget::Display(target), Layout::Rgb16) => SampleEncoding::Rgb16(target),
        (RenderTarget::SceneLinearAp0, Layout::Float(_)) => SampleEncoding::LinearFloat,
        _ => unreachable!("the export plan admits only supported target and layout pairs"),
    }
}

// Use broad, square original-sample demands to amortize planning, submission and
// halo work. Only the pixel representation (not traversal) reaches the codec.
const PREFERRED_TILE_SIDE: u32 = 512;

pub(super) fn render_tiles(
    limits: &wgpu::Limits,
    composition: Composition,
) -> Result<(export::BlockOrder, [u32; 2]), Error> {
    let order = if composition.is_exact() {
        export::BlockOrder::RowMajor
    } else {
        export::BlockOrder::Spatial2x2
    };
    let [width, height] = composition.size();
    let height = height.min(order.max_tile_height(width));
    if height == 0 {
        return Err(Error::Export(
            "image is too wide for a bounded scanline band".into(),
        ));
    }

    let max_rgba_bytes = limits
        .max_buffer_size
        .min(limits.max_storage_buffer_binding_size);
    let mut side = PREFERRED_TILE_SIDE;
    loop {
        let tile = [width.min(side), height.min(side)];
        if u64::from(tile[0]) * u64::from(tile[1]) * 16 <= max_rgba_bytes {
            return Ok((order, tile));
        }
        if side == 1 {
            return Err(Error::Gpu("device cannot store an export pixel".into()));
        }
        side /= 2;
    }
}

pub(super) fn write_calculation(
    context: &evaluation::Context,
    gpu: &crate::gpu::submission::Queue,
    request: Request,
    destination: (&Path, Overwrite),
    check: impl FnMut() -> Result<(), Error>,
) -> Result<execution::Stats, Error> {
    let Request {
        definition,
        composition,
        plan,
    } = request;
    let tiles = render_tiles(&context.device().limits(), composition)?;
    execution::execute_blocks(
        context,
        gpu,
        execution::Request {
            definition,
            composition,
            encoding: sample_encoding(plan),
        },
        tiles.1,
        |render, complete| {
            encode_with_checked(composition, tiles, plan, destination, render, complete)
        },
        check,
    )
}

#[cfg(test)]
#[test]
fn wide_frames_get_shorter_tiles_to_bound_full_width_assembly() {
    let exact = |width| {
        Composition::new(
            [0, 0, width, 2048].into(),
            Default::default(),
            Default::default(),
        )
        .unwrap()
    };
    let straightened = Composition::with_crop(
        [0, 0, 62_000, 4_000].into(),
        Default::default(),
        Default::default(),
        Some(crate::crop::Crop {
            center: [31_000., 2_000.],
            size: [60_000, 2048],
            angle: 0.01,
        }),
    )
    .unwrap();
    let limits = wgpu::Limits::default();
    assert_eq!(render_tiles(&limits, exact(11_648)).unwrap().1, [512; 2]);
    for (composition, rows_per_group) in [(exact(60_000), 1), (straightened, 2)] {
        let [width, height] = render_tiles(&limits, composition).unwrap().1;
        assert_eq!(width, 512);
        assert!((128..512).contains(&height));
        let band_bytes = u64::from(composition.size()[0]) * u64::from(height) * rows_per_group * 12;
        assert!(band_bytes * 3 <= 1 << 30);
    }
}

#[cfg(all(test, target_os = "macos"))]
mod look_lifetime_tests;
#[cfg(all(test, target_os = "macos", feature = "ocio-reference"))]
mod stage_oracle_tests;
