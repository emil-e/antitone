//! Compile selected photographic GPU paths before recording foreground work.

use super::resident;
use crate::evaluation::{CellRegion, Context, Domain, Grid, Value, borrowed_input};
use crate::grade::GradingSnapshot;
use crate::photographic::camera::ProcessingSource;
use crate::photographic::parameters::ProcessingParameters;
use crate::photographic::stages::{
    display_rendering::Target,
    grading::Grading,
    interpretation::{InputTransform, InspectionView, inspect_filtered},
    look,
};
use crate::{
    Error,
    processing::{Calibration, InputInterpretation, NegativeInput},
};
use glam::{DMat3, DVec3};

/// Warm direct and LUT-treated display output and copying to a texture.
pub fn output(context: &Context, targets: &[&Target]) -> Result<(), Error> {
    let input = borrowed_input(Domain {
        bounds: Some(CellRegion::new([0, 0], [1, 1])),
        grid: Grid::axis_aligned([0.; 2], [1.; 2]),
    });
    let write = crate::rendering::attachment::pixels(input.domain().grid);
    context.prewarm_texture(input.clone(), write)?;

    let looked = look::prewarm_value(input.clone())?;
    context.prewarm_image(looked.clone())?;
    for target in targets {
        context.prewarm_texture(target.apply(input.clone())?, write)?;
        context.prewarm_texture(target.apply(looked.clone())?, write)?;
    }
    Ok(())
}

/// Warm grading and source inspection over a filtered working view.
pub fn filtered_view(context: &Context, targets: &[&Target]) -> Result<(), Error> {
    let domain = Domain {
        bounds: Some(CellRegion::new([0, 0], [1, 1])),
        grid: Grid {
            coverage: 1,
            ..Grid::axis_aligned([0.; 2], [1.; 2])
        },
    };
    let mut images = Grading::warmup_values(context.device(), domain)?;
    images.push(inspect_filtered(
        borrowed_input(domain),
        ProcessingParameters::source(),
    )?);

    images_and_output(context, targets, images)
}

/// Warm inspection and positive rendering over an uploaded camera image.
pub fn resident_camera(context: &Context, targets: &[&Target]) -> Result<(), Error> {
    let device = context.device();
    let source = ProcessingSource::new(device, &[[0u16; 4]], DMat3::IDENTITY, None)?;
    let camera = resident::camera_light(&source, resident::raster(&source, [1, 1]))?;
    let inspection = resident::inspection(
        camera.clone(),
        &source,
        None,
        InspectionView::new(DMat3::IDENTITY, 0.)?,
    )?;
    let mut images = vec![inspection];
    let calibration = Calibration { dmin: DVec3::ONE };
    let grading = Grading::new(
        &device.limits(),
        Default::default(),
        GradingSnapshot::new(vec![])?,
        [0, 0, 1, 1].into(),
    )?;
    for input in [
        InputInterpretation::Digital,
        NegativeInput::from(calibration).into(),
        NegativeInput::black_and_white(calibration).into(),
    ] {
        images.push(resident::photograph(
            camera.clone(),
            &source,
            None,
            InputTransform::new(input, DMat3::IDENTITY)?,
            grading.clone(),
            &[],
        )?);
    }

    images_and_output(context, targets, images)
}

fn images_and_output(
    context: &Context,
    targets: &[&Target],
    images: impl IntoIterator<Item = Value>,
) -> Result<(), Error> {
    for image in images {
        context.prewarm_image(image.clone())?;
        for target in targets {
            context.prewarm_image(target.apply(image.clone())?)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{color::OutputTarget, photographic::stages::display_rendering::Targets};

    #[test]
    fn each_path_can_warm_and_reuse_programs_independently() {
        pollster::block_on(async {
            let adapter = crate::gpu::instance()
                .request_adapter(&Default::default())
                .await
                .unwrap();
            let (device, queue) =
                crate::gpu::submission::request_device(&adapter, &Default::default())
                    .await
                    .unwrap();
            let targets = Targets::new(&device, &queue).await.unwrap();
            let chosen = [targets.get(OutputTarget::Rec2020_1000)];

            let check = |name, warm: fn(&Context, &[&Target]) -> Result<(), Error>| {
                let context = Context::new(&device, Default::default());
                assert_eq!(context.compiled_program_count(), 0);

                warm(&context, &chosen).unwrap();
                let warmed = context.compiled_program_count();
                assert!(warmed > 0, "{name} did not prepare any programs");

                warm(&context, &chosen).unwrap();
                assert_eq!(
                    context.compiled_program_count(),
                    warmed,
                    "{name} recompiled programs"
                );
            };
            check("output", output);
            check("filtered view", filtered_view);
            check("resident camera", resident_camera);
        });
    }
}
