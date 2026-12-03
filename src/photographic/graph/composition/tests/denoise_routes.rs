use super::*;
use crate::{
    dust_repair::{RepairOrigin, SupportMask},
    photographic::stages::denoise::DenoiseSettings,
    processing::InputSettings,
};

struct Alternating(evaluation::CellRegion);

impl evaluation::Source for Alternating {
    fn identity(&self) -> Option<evaluation::RetainedKey> {
        Some(evaluation::RetainedKey::new((
            "denoise routing fixture",
            self.0,
        )))
    }

    fn domain(&self) -> Domain {
        Domain {
            bounds: Some(self.0),
            grid: Grid::axis_aligned([0.; 2], [1.; 2]),
        }
    }

    fn read(&self, region: CellRegion) -> Result<Vec<[f32; 4]>, crate::evaluation::Error> {
        Ok((region.y..region.bottom())
            .flat_map(|y| {
                (region.x..region.right()).map(move |x| {
                    let code = 24000. + if x % 2 == 0 { 100. } else { -100. };
                    let stain = if (5..10).contains(&x) && (4..9).contains(&y) {
                        2000.
                    } else {
                        0.
                    };
                    [code + stain, code + stain, code + stain, 0.]
                })
            })
            .collect())
    }
}

#[test]
fn only_negative_sharp_view_and_export_denoise_the_repaired_positive() {
    let (device, queue, renderer) = crate::photographic::test_support::render_context();
    let limits = device.limits();
    let (mut project, id) = project(InputSettings::Digital);
    let record = project.source_mut(id).unwrap();
    let area = [0, 0, 96, 32];
    record.development.dimensions = [area[2], area[3]];
    record.development.active_area = area;
    record.development.camera_to_ap1 = DMat3::IDENTITY.to_cols_array_2d();
    record
        .repairs
        .insert(
            SupportMask::new([5, 4], [5, 5], vec![true; 25]).unwrap(),
            RepairOrigin::Manual,
            [48, 0],
        )
        .unwrap();
    project.roll.exposure = 1.;
    let codes = evaluation::source(Arc::new(Alternating(area.try_into().unwrap())));
    for input in [
        InputSettings::Digital,
        InputSettings::negative(crate::processing::Calibration {
            dmin: DVec3::splat(0.8),
            dmax: DVec3::splat(0.1),
        }),
    ] {
        project.input = input;
        project.source_mut(id).unwrap().development_mode =
            crate::project::DevelopmentMode::for_input(input);
        let off = project.image_recipe(id).unwrap();
        let settings = DenoiseSettings {
            scale: 1.,
            luminance: 1.,
            chroma: 0.,
        };
        let frame = FrameRaster::full(off.composition).unwrap();
        let view = |recipe, quality| {
            physical_view(&limits, codes.clone(), None, recipe, (frame, quality))
                .unwrap()
                .0
        };
        let export = |recipe| processed_originals(&limits, codes.clone(), None, recipe).unwrap();
        let InputSettings::Film {
            noise_reduction, ..
        } = &mut project.input
        else {
            assert!(off.denoise.is_none());
            let repaired = original_neutral(codes.clone(), None, &off).unwrap();
            let denoised = denoise::apply(repaired, settings).unwrap();
            for result in [export(&off), view(&off, PreviewQuality::Detail)] {
                assert!(
                    result
                        .ancestors()
                        .all(|node| !node.same_definition(&denoised))
                );
            }
            continue;
        };
        *noise_reduction = settings;
        let on = project.image_recipe(id).unwrap();
        let repaired = original_neutral(codes.clone(), None, &on).unwrap();
        let denoised = denoise::apply(repaired.clone(), settings).unwrap();
        assert!(repaired.same_definition(&original_neutral(codes.clone(), None, &off).unwrap()));
        let sharp_originals = export(&on);
        assert!(
            sharp_originals
                .ancestors()
                .any(|value| value.same_definition(&denoised))
        );
        let noisy = read(&renderer, &queue, export(&off));
        let clean = read(&renderer, &queue, sharp_originals);
        let contrast = |pixels: &[[f32; 4]]| (pixels[53][0] - pixels[54][0]).abs();
        assert!(contrast(&noisy) > 1e-4);
        assert!(contrast(&clean) < 0.5 * contrast(&noisy));

        let sharp_view = view(&on, PreviewQuality::Detail);
        assert!(
            sharp_view
                .ancestors()
                .any(|value| value.same_definition(&denoised))
        );
        let navigation = view(&on, PreviewQuality::Navigation);
        assert!(navigation.same_definition(&view(&off, PreviewQuality::Detail)));
        assert!(!navigation.same_definition(&sharp_view));
    }
}
