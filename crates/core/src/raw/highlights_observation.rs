//! Read-only photographic source-development diagnostic; outputs stay in .cache.
use crate::evaluation::*;
use crate::photographic::{
    camera,
    graph::original_image,
    stages::{grading::Grading, interpretation::InputTransform},
};
use crate::{
    grade::GradingSnapshot,
    processing::{FilmBaseline, InputSettings},
    render_fixture::RenderFixture,
    scan::CapturedSource,
};
use std::{
    path::{Path, PathBuf},
    time::Instant,
};

fn render(
    _device: &wgpu::Device,
    queue: &crate::gpu::submission::Queue,
    renderer: &RenderFixture,
    image: Value,
    crop: CellRegion,
    size: [u32; 2],
    path: &Path,
) {
    let display = renderer
        .drt
        .get(crate::rendering::OutputTarget::Srgb)
        .apply(image)
        .unwrap();
    let domain = Domain {
        bounds: Some(CellRegion::new([0, 0], size)),
        grid: Grid::axis_aligned(
            [crop.x as f64, crop.y as f64],
            [
                f64::from(crop.width) / f64::from(size[0]),
                f64::from(crop.height) / f64::from(size[1]),
            ],
        ),
    };
    let image = crate::reconstruction::reconstruct(display, domain).unwrap();
    let request = renderer
        .evaluation()
        .request(
            image,
            Region {
                bounds: domain.finite().unwrap(),
                grid: domain.grid,
            },
            Tiling { tile: [256, 128] },
        )
        .unwrap();
    let mut rgb = image::RgbImage::new(size[0], size[1]);
    renderer
        .evaluation()
        .read(
            queue,
            &request,
            || false,
            |region, pixels| {
                for (i, pixel) in pixels.iter().enumerate() {
                    assert!(pixel.iter().all(|v| v.is_finite()));
                    let bytes = std::array::from_fn(|c| {
                        (crate::rendering::OutputTarget::Srgb
                            .encode(f64::from(pixel[c]))
                            .unwrap()
                            .clamp(0., 1.)
                            * 255.)
                            .round() as u8
                    });
                    rgb.put_pixel(
                        region.x as u32 + i as u32 % region.width,
                        region.y as u32 + i as u32 / region.width,
                        image::Rgb(bytes),
                    );
                }
                Ok(())
            },
        )
        .unwrap()
        .unwrap();
    rgb.save(path).unwrap();
}

#[test]
#[ignore = "private Bayer/X-Trans/DNG development and original-sample GPU rendering; set ANTITONE_HIGHLIGHT_SAMPLES and enable image/png"]
fn supplied_early_highlights_source_observation() {
    let root = PathBuf::from(
        std::env::var_os("ANTITONE_HIGHLIGHT_SAMPLES").expect("set ANTITONE_HIGHLIGHT_SAMPLES"),
    );
    let output = Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../.cache/raw-highlights/photographs"
    ));
    std::fs::create_dir_all(output).unwrap();
    let (device, queue, renderer) = crate::photographic::test_support::render_context();
    renderer.evaluation().set_retention_limit(0);
    for (name, relative) in [
        (
            "zv1",
            "non-scans/Sony - ZV-1 - 12bit 12bit compressed (3_2).ARW",
        ),
        ("m9", "dng/leica-m9.dng"),
        ("q2", "dng/leica-q2.dng"),
        ("xtrans", "negative-validation-online/_DSF3321.RAF"),
        ("xtrans-daylight", "negative-validation-online/DSCF4243.RAF"),
        ("gr3", "dng/ricoh-gr-iii.dng"),
        ("gr3x", "dng/ricoh-gr-iiix.dng"),
    ] {
        let mut timings = Vec::new();
        let mut retained = None;
        for _ in 0..3 {
            let start = Instant::now();
            let scan = CapturedSource::open(&root.join(relative)).unwrap();
            timings.push(start.elapsed().as_secs_f64() * 1000.);
            retained = Some(scan);
        }
        let scan = retained.unwrap();
        if name == "zv1" {
            assert!(
                scan.capture()
                    .header()
                    .corrections
                    .reconstructed
                    .iter()
                    .any(|correction| matches!(
                        correction,
                        crate::raw::capture::Correction::Radial(_)
                    )),
                "Sony optics must remain enabled"
            );
        }
        let start = Instant::now();
        let light = camera::camera_source(&scan).unwrap();
        let area = scan.area();
        let mut hash = blake3::Hasher::new();
        // Keep the hash in raster order without reading a full photograph into host memory.
        for offset in (0..area.height).step_by(1024) {
            let strip = crate::raw::Rect {
                y: area.y + offset,
                height: 1024.min(area.height - offset),
                ..area
            };
            let pixels = camera::read(
                renderer.evaluation(),
                &queue,
                light.clone(),
                strip,
                [strip.width, strip.height],
                || false,
            )
            .unwrap();
            hash.update(bytemuck::cast_slice(&pixels));
        }
        println!(
            "{name} capture_ms={timings:?} develop_read_hash_ms={} capture_bytes={} camera_hash={}",
            start.elapsed().as_secs_f64() * 1000.,
            scan.retained_bytes(),
            hash.finalize()
        );
        let bounds = crate::geometry::cell_region(area).unwrap();
        for ev in [0., -2.] {
            let program = InputTransform::from_camera(
                InputSettings::Digital {},
                &scan.info().transforms,
                None,
            )
            .unwrap();
            let grading = Grading::new(
                &device.limits(),
                FilmBaseline {
                    exposure: ev,
                    ..Default::default()
                },
                GradingSnapshot::new(vec![]).unwrap(),
                scan.area(),
            )
            .unwrap();
            let image = original_image(light.clone(), None, program, grading, &[]).unwrap();
            let height =
                (f64::from(bounds.height) * 1280. / f64::from(bounds.width)).round() as u32;
            render(
                &device,
                &queue,
                &renderer,
                image.clone(),
                bounds,
                [1280, height],
                &output.join(format!("{name}-ev{ev}.png")),
            );
            if name == "zv1" {
                render(
                    &device,
                    &queue,
                    &renderer,
                    image.clone(),
                    bounds,
                    [bounds.width, bounds.height],
                    &output.join(format!("{name}-full-ev{ev}.png")),
                );
            }
            let crop = match name {
                "m9" => CellRegion::new(
                    [
                        bounds.x + bounds.width as i32 * 3 / 4,
                        bounds.y + bounds.height as i32 / 10,
                    ],
                    [768, 768],
                ),
                "q2" => CellRegion::new([3304, 2952], [768, 768]),
                "xtrans" => CellRegion::new([1300, 0], [2048, 1200]),
                _ => CellRegion::new([bounds.x + bounds.width as i32 / 3, bounds.y], [768, 384]),
            };
            render(
                &device,
                &queue,
                &renderer,
                image,
                crop,
                [crop.width, crop.height],
                &output.join(format!("{name}-detail-ev{ev}.png")),
            );
        }
    }
}
