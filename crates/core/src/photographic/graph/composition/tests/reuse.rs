use super::*;
use crate::evaluation::{Image, ImageBacking, ImageFormat, ImageLayout, Materializations};
use crate::photographic::graph::request::PhotographRequest;

pub(super) fn materialize(
    renderer: &crate::render_fixture::RenderFixture,
    queue: &crate::gpu::submission::Queue,
    scope: &Materializations,
    image: Value,
    bounds: CellRegion,
) -> Image<ImageLayout> {
    let context = renderer.evaluation();
    let evaluation = context
        .request(
            image.clone(),
            Region {
                bounds,
                grid: image.domain().grid,
            },
            Tiling {
                tile: [bounds.width, bounds.height],
            },
        )
        .unwrap();
    pollster::block_on(
        context
            .materialize(
                queue,
                scope,
                evaluation,
                ImageFormat::Rgba32Float,
                ImageBacking::Buffer,
            )
            .unwrap(),
    )
    .unwrap()
}

#[test]
fn changed_looks_request_a_new_photograph_but_reuse_the_upstream_gpu_product() {
    use crate::colour_treatments::{Lut3D, LutAsset};
    use futures_util::FutureExt;
    let (device, queue, renderer) = crate::photographic::test_support::render_context();
    let (mut project, id) = project(crate::processing::InputSettings::Digital {});
    let plain_recipe = Arc::new(super::fixture_recipe(&project, id));
    let light = evaluation::source(Arc::new(CameraLight));
    let plain =
        original_grid_from_light(&device.limits(), light.clone(), None, &plain_recipe).unwrap();
    renderer.evaluation().set_retention_limit(0);
    let scope = renderer.evaluation().materializations();
    let bounds = plain.domain().finite().unwrap();
    let first = materialize(&renderer, &queue, &scope, plain.clone(), bounds);
    let initial_pixels =
        crate::evaluation_gpu::read_rgba32f(&device, &queue, first.as_buffer().unwrap());

    let lut = Arc::new(Lut3D::new(2, [0.; 3], [1.; 3], vec![[0.4, 0.3, 0.2]; 8]).unwrap());
    project.rendering.lut = Some(Arc::new(LutAsset::new("Look".into(), lut)));
    let looked_recipe = Arc::new(super::fixture_recipe(&project, id));
    let request = PhotographRequest::Recipe(looked_recipe.clone());
    assert!(PhotographRequest::Recipe(plain_recipe.clone()) != request);
    let looked =
        original_grid_from_light(&device.limits(), light.clone(), None, &looked_recipe).unwrap();
    let upstream = materialize(&renderer, &queue, &scope, looked.clone(), bounds);
    assert!(Arc::ptr_eq(&first.image, &upstream.image));

    let target = crate::rendering::OutputTarget::Srgb;
    let display = async |recipe: &ImageRecipe| {
        let scene = photograph(
            &device.limits(),
            Measurements::Original(light.clone()),
            None,
            recipe,
            Finish::SampleGrid,
            renderer.looks(),
            Fidelity::AllowOmissions,
        )
        .await
        .unwrap();
        renderer.drt(target).apply(scene).unwrap()
    };
    let plain_output = display(&plain_recipe).now_or_never().unwrap();
    assert!(display(&looked_recipe).now_or_never().is_none());
    assert_eq!(
        renderer.looks().uploads(),
        0,
        "discarded graph uploaded a LUT"
    );
    let looked_output = pollster::block_on(display(&looked_recipe));
    let warm = display(&looked_recipe)
        .now_or_never()
        .expect("live LUT deferred");
    assert!(warm.same_definition(&looked_output));
    assert_eq!(renderer.looks().uploads(), 1);
    assert!(!plain_output.same_definition(&looked_output));
    assert_ne!(
        read(&renderer, &queue, plain_output),
        read(&renderer, &queue, looked_output)
    );

    // Control: upstream changes must not inherit the downstream-only reuse above.
    project.photo_mut(id).unwrap().adjustment_layers = Some(
        crate::project::AdjustmentLayers::with_global(crate::grade::GradeSettings {
            exposure: 1.,
            ..Default::default()
        })
        .unwrap(),
    );
    let changed_recipe = super::fixture_recipe(&project, id);
    let changed =
        original_grid_from_light(&device.limits(), light.clone(), None, &changed_recipe).unwrap();
    assert!(
        original_repaired(light.clone(), None, &plain_recipe)
            .unwrap()
            .same_definition(&original_repaired(light, None, &changed_recipe).unwrap())
    );
    let changed = materialize(&renderer, &queue, &scope, changed, bounds);
    assert!(!Arc::ptr_eq(&first.image, &changed.image));
    let changed_pixels =
        crate::evaluation_gpu::read_rgba32f(&device, &queue, changed.as_buffer().unwrap());
    for (initial, changed) in initial_pixels.iter().zip(changed_pixels) {
        for channel in 0..3 {
            assert!((changed[channel] - 2. * initial[channel]).abs() < 2e-6);
        }
    }
}

#[test]
fn disabled_effect_edits_are_captured_without_replacing_an_unchanged_gpu_calculation() {
    let (device, queue, renderer) = crate::photographic::test_support::render_context();
    let (mut project, id) = project(crate::processing::InputSettings::Digital {});
    let before_recipe = super::fixture_recipe(&project, id);
    let light = evaluation::source(Arc::new(CameraLight));
    let before =
        original_grid_from_light(&device.limits(), light.clone(), None, &before_recipe).unwrap();
    renderer.evaluation().set_retention_limit(0);
    let scope = renderer.evaluation().materializations();
    let bounds = before.domain().finite().unwrap();
    let before = materialize(&renderer, &queue, &scope, before, bounds);
    project.rendering.halation.strength = 0.4;
    project.rendering.grain.amount = 0.1;
    let after_recipe = super::fixture_recipe(&project, id);
    assert_ne!(before_recipe, after_recipe);
    let after = original_grid_from_light(&device.limits(), light, None, &after_recipe).unwrap();
    let after = materialize(&renderer, &queue, &scope, after, bounds);
    assert!(Arc::ptr_eq(&before.image, &after.image));
}
