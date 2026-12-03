#![cfg(all(
    feature = "raw",
    feature = "gpu",
    feature = "export",
    target_os = "macos"
))]

use antitone::{
    crop::Crop,
    evaluation::{self, CellRegion, Domain, Grid, Source},
    export::{FileFormat, Overwrite, Plan, RenderTarget},
    geometry::{Composition, Flips, PhotoOrientation, QuarterTurns, RollOrientation},
    gpu_export::{Request, write},
    rendering::OutputTarget,
};
use std::sync::Arc;
use tiff::decoder::{Decoder, DecodingResult};

// A 5×3 source with a nonzero origin. Below the sRGB knee, linear light times
// 12.92 encodes the row-major source index exactly at RGB16 precision.
struct Indexed;

impl Source for Indexed {
    fn domain(&self) -> Domain {
        Domain {
            bounds: Some([12, 7, 5, 3].into()),
            grid: Grid::axis_aligned([0.; 2], [1.; 2]),
        }
    }

    fn read(&self, region: CellRegion) -> Result<Vec<[f32; 4]>, antitone::evaluation::Error> {
        Ok((region.y..region.bottom())
            .flat_map(|y| {
                (region.x..region.right()).map(move |x| {
                    let code = (y - 7) * 5 + x - 12;
                    let value = code as f32 / (65535. * 12.92);
                    [value, value, value, 0.]
                })
            })
            .collect())
    }
}

#[test]
fn gpu_export_permutes_original_cells_by_roll_then_photo_orientation() {
    let (device, queue) = pollster::block_on(async {
        let adapter = antitone::gpu::instance()
            .request_adapter(&Default::default())
            .await
            .unwrap();
        antitone::gpu::submission::request_device(&adapter, &Default::default())
            .await
            .unwrap()
    });
    let context = evaluation::Context::new(&device, Default::default());
    let area =
        antitone::geometry::SourceRegion::try_from(Indexed.domain().finite().unwrap()).unwrap();
    let source = evaluation::source(Arc::new(Indexed));
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("oriented.tif");
    let photo = PhotoOrientation {
        turns: QuarterTurns::One,
        flips: Flips {
            horizontal: false,
            vertical: true,
        },
    };
    for (turns, cropped, size, indices) in [
        (QuarterTurns::Zero, true, [2, 3], &[5, 0, 6, 1, 7, 2][..]),
        (QuarterTurns::One, true, [3, 2], &[7, 6, 5, 2, 1, 0]),
        (QuarterTurns::Two, true, [2, 3], &[2, 7, 1, 6, 0, 5]),
        (QuarterTurns::Three, true, [3, 2], &[0, 1, 2, 5, 6, 7]),
        (
            QuarterTurns::Zero,
            false,
            [3, 5],
            &[10, 5, 0, 11, 6, 1, 12, 7, 2, 13, 8, 3, 14, 9, 4],
        ),
        (
            QuarterTurns::One,
            false,
            [5, 3],
            &[14, 13, 12, 11, 10, 9, 8, 7, 6, 5, 4, 3, 2, 1, 0],
        ),
        (
            QuarterTurns::Two,
            false,
            [3, 5],
            &[4, 9, 14, 3, 8, 13, 2, 7, 12, 1, 6, 11, 0, 5, 10],
        ),
        (
            QuarterTurns::Three,
            false,
            [5, 3],
            &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14],
        ),
    ] {
        let roll = RollOrientation {
            turns,
            horizontal: true,
            vertical: false,
        };
        let crop = cropped.then(|| Crop::from_region([12, 7, 3, 2].into()));
        let composition = Composition::with_crop(area, roll, photo, crop).unwrap();
        write(
            &context,
            &queue,
            Request {
                definition: source.clone(),
                composition,
                plan: Plan::new(RenderTarget::Display(OutputTarget::Srgb), FileFormat::Tiff)
                    .unwrap(),
            },
            &path,
            Overwrite::Confirmed,
        )
        .unwrap();

        let mut decoder = Decoder::new(std::fs::File::open(&path).unwrap()).unwrap();
        assert_eq!(decoder.dimensions().unwrap(), (size[0], size[1]));
        let DecodingResult::U16(actual) = decoder.read_image().unwrap() else {
            panic!("expected RGB16")
        };
        let expected: Vec<_> = indices.iter().flat_map(|&index| [index; 3]).collect();
        assert_eq!(actual, expected, "{turns:?}, cropped={cropped}");
    }
}
