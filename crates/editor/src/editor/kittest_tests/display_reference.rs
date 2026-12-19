use super::{Editor, Harness};
use crate::rendering::preview::PreviewRenderer;
use crate::{
    evaluation::{self, CellRegion, Domain, Grid, Region, Source, Tiling},
    rendering::OutputTarget,
};
use glam::DVec3;
use std::sync::Arc;

/// Target-linear output for a declared scene value, before editor presentation.
pub(super) fn display_reference(
    harness: &Harness<'_, Editor>,
    target: OutputTarget,
) -> impl Fn(DVec3) -> DVec3 + use<> {
    #[cfg(target_os = "macos")]
    {
        let _ = harness;
        let renderer = crate::ocio::CpuRenderer::new(target).unwrap();
        move |scene| renderer.render(&[scene]).unwrap()[0].as_dvec3()
    }
    #[cfg(not(target_os = "macos"))]
    {
        // This checks the composed view against the standalone DRT, not the DRT's arithmetic.
        let preview = harness.read(|editor| editor.display.renderer.clone().unwrap());
        move |scene| standalone_output(&preview, target, scene)
    }
}

fn standalone_output(preview: &PreviewRenderer, target: OutputTarget, scene: DVec3) -> DVec3 {
    struct SceneSample([f32; 4]);

    impl Source for SceneSample {
        fn domain(&self) -> Domain {
            Domain {
                bounds: Some(CellRegion::new([0, 0], [1, 1])),
                grid: Grid::axis_aligned([0.; 2], [1.; 2]),
            }
        }

        fn read(&self, region: CellRegion) -> Result<Vec<[f32; 4]>, antitone::evaluation::Error> {
            assert_eq!(Some(region), self.domain().bounds);
            Ok(vec![self.0])
        }
    }

    let [r, g, b] = scene.as_vec3().to_array();
    let source = SceneSample([r, g, b, 1.]);
    let domain = source.domain();
    let targets = preview.targets().unwrap();
    let display = targets
        .get(target)
        .apply(evaluation::source(Arc::new(source)))
        .unwrap();
    let bounds = domain.finite().unwrap();
    let request = preview
        .evaluation()
        .request(
            display,
            Region {
                bounds,
                grid: domain.grid,
            },
            Tiling { tile: [1, 1] },
        )
        .unwrap();

    let mut result = None;
    preview
        .evaluation()
        .read(
            preview.queue(),
            &request,
            || false,
            |region, pixels| {
                assert_eq!(region, bounds);
                let [[r, g, b, _]] = pixels else {
                    panic!("expected exactly one display sample, got {}", pixels.len());
                };
                assert!(
                    result
                        .replace(DVec3::new(f64::from(*r), f64::from(*g), f64::from(*b)))
                        .is_none()
                );
                Ok(())
            },
        )
        .unwrap()
        .unwrap();
    result.unwrap()
}

#[cfg(target_os = "macos")]
#[test]
fn standalone_display_reference_agrees_with_ocio_for_distinct_scene_samples() {
    super::editor_harness(|harness, _| {
        let preview = harness.read(|editor| editor.display.renderer.clone().unwrap());
        for target in [OutputTarget::Srgb, OutputTarget::DisplayP3] {
            let ocio = display_reference(&harness, target);
            for scene in [DVec3::new(0.18, 0.035, 0.008), DVec3::new(0.02, 0.8, 0.3)] {
                let actual = standalone_output(&preview, target, scene);
                let expected = ocio(scene);
                assert!(
                    (actual - expected).abs().max_element() < 0.001,
                    "{target:?} {scene:?}: {actual:?} vs {expected:?}",
                );
            }
        }
    });
}
