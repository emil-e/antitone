//! Source interpretation, photographic grade, original repairs and ordered pixel stages.

use crate::Error;
use crate::acquisition::Plan;
use crate::acquisition::Request as AcquisitionRequest;
use crate::acquisition::Sampling;
use crate::acquisition::camera::ProcessingSource;
use crate::acquisition::raster::Raster;
use crate::evaluation::Context;
use crate::frame_raster::FrameRaster;
use crate::geometry::Composition;
use crate::photographic::test_inputs::AuthoredPhotograph;
use crate::rendering::recorded_image::Prepared;

/// A resident camera grid is the complete representation supplied by its adapter.
/// Original tiles instead supply their acquisition plan, including real-source support.
pub(crate) fn resident_plan(
    source: &ProcessingSource,
    input: &AuthoredPhotograph,
) -> Result<Option<Plan>, Error> {
    input.require_source(source)?;
    let stages = input.definition();
    let Some(geometry) = source.geometry() else {
        return if stages.is_empty() {
            Ok(None)
        } else {
            Err(Error::Gpu(
                "pixel processing requires declared raster geometry".into(),
            ))
        };
    };
    let region = geometry.region();
    let size = geometry.size();
    let composition = Composition::new(region, Default::default(), Default::default())?;
    let output = FrameRaster {
        output: size,
        ..FrameRaster::full(composition)?
    };
    Plan::for_graph(
        AcquisitionRequest {
            output,

            sampling: Sampling::CameraCells { region, size },
        },
        |input| stages.sampling_image(input),
    )
    .map(Some)
}

pub(crate) struct Request<'a> {
    pub source: &'a ProcessingSource,
    pub input: &'a AuthoredPhotograph,
    pub plan: Option<&'a Plan>,
    /// Supplied sample arrangement, not a fallback for original-coordinate geometry.
    pub layout: [u32; 2],
}

impl<'a> Request<'a> {
    pub fn new(
        source: &'a ProcessingSource,
        input: &'a AuthoredPhotograph,
        plan: Option<&'a Plan>,
        layout: [u32; 2],
    ) -> Self {
        Self {
            source,
            input,
            plan,
            layout,
        }
    }

    pub fn encode(
        self,
        context: &Context,
        encoder: &mut wgpu::CommandEncoder,
        working: &wgpu::Buffer,
    ) -> Result<Prepared, Error> {
        self.input.require_source(self.source)?;
        if let Some(plan) = self.plan {
            let geometry = self.source.geometry().ok_or(Error::InvalidParameter(
                "planned processing requires source geometry",
            ))?;
            let (region, size) = match (plan.input(), plan.sampling()) {
                (crate::acquisition::ProcessingRaster::Originals(region), _) => {
                    (region, [region.width, region.height])
                }
                (_, Sampling::CameraCells { region, size }) => (region, size),
                _ => {
                    return Err(Error::InvalidParameter(
                        "camera raster execution requires original or resident cells",
                    ));
                }
            };
            if geometry.region() != region || geometry.size() != size {
                return Err(Error::InvalidParameter(
                    "processing source layout differs from plan",
                ));
            }
        }
        let raster = self.plan.map(Raster::planned).unwrap_or_else(|| {
            self.source
                .geometry()
                .map(|geometry| Raster::region(geometry.region(), geometry.size()))
                .unwrap_or_else(|| Raster::native([0, 0, self.layout[0], self.layout[1]].into()))
        });
        let device = context.device();
        let root = crate::photographic::graph::authoring::PhotographTaps::from_resident_fixture(
            &device.limits(),
            self.source,
            self.input,
            raster,
        )?
        .processed;
        let prepared = Prepared::from_composition(device, raster, root, context.clone())?;
        prepared.encode_from(device, encoder, &self.source.input, working)?;
        Ok(prepared)
    }
}

#[cfg(all(test, target_os = "macos", feature = "render"))]
mod tests {
    use super::*;
    use crate::{acquisition::camera::SourceGeometry, photographic::stages::grain::GrainPreset};

    #[test]
    fn resident_cells_keep_native_flags_and_reject_a_same_sized_but_relabelled_source_grid() {
        let (device, _queue, renderer) = crate::photographic::test_support::render_context();
        let source = ProcessingSource::new_continuous(
            &device,
            &[[12000., 16000., 18000., 0.]; 4],
            glam::DMat3::IDENTITY,
            Some(SourceGeometry::new([10, 20, 2, 2], [2, 2]).unwrap()),
        )
        .unwrap();

        let input = AuthoredPhotograph::new(
            &device.limits(),
            crate::processing::InputSettings::Digital {},
            Default::default(),
            crate::adjustment_layers::AdjustmentLayerSnapshot::new(vec![]).unwrap(),
            glam::DMat3::IDENTITY,
            [10, 20, 2, 2].into(),
        )
        .unwrap()
        .with_definition(
            crate::photographic::graph::authoring::Assembly::emulation(
                GrainPreset::ThirtyFiveMm.settings(),
                Default::default(),
                [2000; 2],
                17,
            )
            .unwrap(),
        );
        let plan = resident_plan(&source, &input).unwrap().unwrap();
        assert_eq!(
            Raster::planned(&plan).dimensions[2],
            0,
            "resident native flags do not require the footprint-coverage bit"
        );
        let unrelated = resident_plan(
            &{
                ProcessingSource::new_continuous(
                    &device,
                    &[[12000., 16000., 18000., 0.]; 4],
                    glam::DMat3::IDENTITY,
                    Some(SourceGeometry::new([11, 20, 2, 2], [2, 2]).unwrap()),
                )
                .unwrap()
            },
            &input,
        )
        .unwrap()
        .unwrap();
        let output =
            crate::acquisition::raster::buffer(&device, [2, 2], "source-layout admission").unwrap();
        let mut encoder = device.create_command_encoder(&Default::default());
        let _prepared = Request::new(&source, &input, Some(&plan), plan.input().size())
            .encode(renderer.evaluation(), &mut encoder, &output)
            .expect("matching source layout must be encodable");
        assert!(
            matches!(
                Request::new(&source, &input, Some(&unrelated), plan.input().size()).encode(
                    renderer.evaluation(),
                    &mut encoder,
                    &output
                ),
                Err(Error::InvalidParameter(
                    "processing source layout differs from plan"
                ))
            ),
            "equal byte count cannot relabel the supplied source coordinates"
        );
    }
}
