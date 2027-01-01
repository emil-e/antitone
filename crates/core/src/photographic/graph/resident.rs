//! Photographs over already-sampled camera cells. The source owns their raster declaration.

use super::*;
use crate::photographic::raster::Raster;
use crate::photographic::stages::interpretation::{InputTransform, InspectionView};

pub(crate) fn raster(source: &ProcessingSource, layout: [u32; 2]) -> Raster {
    match source.geometry() {
        Some(geometry) => Raster::region(geometry.region(), geometry.size()),
        None => Raster::native([0, 0, layout[0], layout[1]].into()),
    }
}

pub(crate) fn camera_light(source: &ProcessingSource, raster: Raster) -> Result<Value, Error> {
    if u64::from(raster.size()[0]) * u64::from(raster.size()[1]) != u64::from(source.pixel_count())
    {
        return Err(Error::InvalidParameter(
            "camera sample count differs from raster",
        ));
    }
    let domain = Domain {
        bounds: Some(CellRegion::new([0, 0], raster.size())),
        grid: Grid::from(raster),
    };
    Ok(Value::from_operation(
        domain,
        None,
        ResidentCamera {
            domain,
            identity: Arc::downgrade(&source.identity),
            pixels: source.input.clone(),
            continuous: source.continuous,
        },
    ))
}

pub(crate) fn photograph(
    camera: Value,
    source: &ProcessingSource,
    field: Option<Arc<GpuFlatField>>,
    program: InputTransform,
    grading: Grading,
    repairs: &[crate::repair::Repair],
) -> Result<Value, Error> {
    let geometry = source.geometry();
    grading.require_geometry(geometry)?;
    if let Some(geometry) = geometry.filter(|geometry| geometry.is_pair()) {
        let area = grading.area();
        if geometry.regions().any(|region| {
            region.x < area.x
                || region.y < area.y
                || region.x >= area.x + area.width
                || region.y >= area.y + area.height
        }) {
            return Err(Error::Gpu(
                "composed input and source geometry regions differ".into(),
            ));
        }
    }
    if !repairs.is_empty() && geometry.is_none() {
        return Err(Error::Gpu(
            "repair rendering needs original source geometry".into(),
        ));
    }
    let grading = grading.for_grid(0).with_camera_coordinates(geometry);
    program.validate_source_range(field.as_deref(), source.source_gain())?;
    let mapping = Mapping::Resident(geometry);
    let corrected = camera_image(camera, field, mapping)?;
    composition::graded_source(corrected, program, mapping, &grading, repairs)
}

pub(crate) fn inspection(
    camera: Value,
    source: &ProcessingSource,
    field: Option<Arc<GpuFlatField>>,
    view: InspectionView,
) -> Result<Value, Error> {
    composition::inspection(
        camera,
        field,
        Mapping::Resident(source.geometry()),
        source.camera_matrix(),
        source.source_gain(),
        view,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::evaluation::Grid;
    use crate::photographic::camera::SourceGeometry;
    use glam::DMat3;

    #[cfg(all(feature = "raw", feature = "project"))]
    #[test]
    fn constructed_resident_matrix_admission_uses_the_uploaded_source_range() {
        let (device, _, _) = crate::photographic::test_support::render_context();
        let geometry = SourceGeometry::new([0, 0, 2, 2], [1, 1]).unwrap();
        let matrix = DMat3::IDENTITY * (f64::from(f32::MAX) / 512.);
        let physical =
            ProcessingSource::new_continuous(&device, &[[1., 1., 1., 0.]], matrix, Some(geometry))
                .unwrap();
        let constructed = ProcessingSource::new_constructed(
            &device,
            &[[1024., 1., 1., 0.]],
            matrix,
            Some(geometry),
        )
        .unwrap();
        for (source, admitted) in [(&physical, true), (&constructed, false)] {
            let light = camera_light(source, raster(source, [1, 1])).unwrap();
            let program =
                InputTransform::new(crate::processing::InputSettings::Digital {}, matrix).unwrap();
            let grading = Grading::new(
                &device.limits(),
                Default::default(),
                crate::grade::GradingSnapshot::new(Vec::new()).unwrap(),
                geometry.region(),
            )
            .unwrap();
            assert_eq!(
                photograph(light.clone(), source, None, program, grading, &[]).is_ok(),
                admitted
            );
            let view = InspectionView::new(DMat3::IDENTITY, 0.).unwrap();
            assert_eq!(inspection(light, source, None, view).is_ok(), admitted);
        }
    }

    #[cfg(all(feature = "raw", feature = "project"))]
    #[test]
    fn constructed_sampled_correction_admission_uses_the_uploaded_source_range() {
        let (device, _, _) = crate::photographic::test_support::render_context();
        let geometry = SourceGeometry::new([0, 0, 2, 2], [1, 1]).unwrap();
        let field = Arc::new(
            GpuFlatField::new(
                &device,
                Arc::new(
                    crate::flat_field::FlatField::from_nodes(
                        [0, 0, 2, 2],
                        [2, 2],
                        vec![glam::DVec3::splat(5e34); 4],
                    )
                    .unwrap(),
                ),
            )
            .unwrap(),
        );
        let physical = ProcessingSource::new_continuous(
            &device,
            &[[1., 1., 1., 0.]],
            DMat3::IDENTITY,
            Some(geometry),
        )
        .unwrap();
        let constructed = ProcessingSource::new_constructed(
            &device,
            &[[1024., 1., 1., 0.]],
            DMat3::IDENTITY,
            Some(geometry),
        )
        .unwrap();
        assert!(
            super::super::source::sampled_light(&physical, [1, 1], Some(field.clone())).is_ok()
        );
        assert!(super::super::source::sampled_light(&constructed, [1, 1], Some(field)).is_err());
    }

    #[test]
    fn resident_camera_value_uses_the_uploaded_raster_geometry() {
        let (device, _, _) = crate::photographic::test_support::render_context();
        let geometry = SourceGeometry::new([17, 23, 10, 6], [4, 2]).unwrap();
        let source =
            ProcessingSource::new(&device, &[[0; 4]; 8], DMat3::IDENTITY, Some(geometry)).unwrap();

        let value = camera_light(&source, raster(&source, [2, 4])).unwrap();
        let domain = value.domain();
        assert_eq!(domain.bounds, Some(CellRegion::new([0, 0], [4, 2])));
        assert_eq!(domain.grid, Grid::axis_aligned([17., 23.], [2.5, 3.]));
    }
}
