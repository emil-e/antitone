//! Camera-light correction and its immutable, reusable gain map.

use crate::evaluation::{Function, Shared};
use crate::photographic::camera::{Mapping, SourceGeometry, coordinates};
use crate::photographic::parameters::CameraMatrix;
use crate::{Error, flat_field::FlatField};
use coordinates::SourceCoordinates;
use glam::{DMat3, DVec3};
use std::sync::Arc;
use wgpu::util::DeviceExt;

pub(crate) mod operation;
#[cfg(all(feature = "render", feature = "raw", feature = "project"))]
pub mod resources;

/// Immutable roll resource; no expanded or corrected full-resolution source is retained.
pub struct GpuFlatField {
    nodes: wgpu::Buffer,
    field: Arc<FlatField>,
    bounds: (DVec3, DVec3),
}

impl GpuFlatField {
    pub fn new(device: &wgpu::Device, field: Arc<FlatField>) -> Result<Self, Error> {
        let a = field.area();
        SourceGeometry::new(a, [1, 1])?;
        let nodes: Vec<[f32; 3]> = field
            .padded_nodes()
            .map(|g| g.as_vec3().to_array())
            .collect();
        if nodes.iter().flatten().any(|v| !v.is_finite()) {
            return Err(Error::Gpu("flat-field gains exceed the f32 range".into()));
        }
        if nodes.len() as u64 * 12 > device.limits().max_storage_buffer_binding_size {
            return Err(Error::Gpu("flat-field grid exceeds GPU limits".into()));
        }
        Ok(Self {
            nodes: device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("shared camera RGB flat-field gains"),
                contents: bytemuck::cast_slice(&nodes),
                usage: wgpu::BufferUsages::STORAGE,
            }),
            bounds: field.bounds(),
            field,
        })
    }

    pub fn byte_len(&self) -> u64 {
        self.nodes.size()
    }

    pub fn field(&self) -> &Arc<FlatField> {
        &self.field
    }

    fn bind(field: Option<&Self>, mapping: Mapping, function: Function) -> Result<Function, Error> {
        let geometry = match mapping {
            Mapping::Originals => None,
            Mapping::Resident(geometry) => {
                if field.is_some() && geometry.is_none() {
                    return Err(Error::InvalidParameter(
                        "corrected source requires geometry",
                    ));
                }
                geometry
            }
        };
        Ok(match field {
            Some(field) => function
                .with_uniform(5, &FieldGeometry::new(field, geometry))
                .with_shared(4, Shared::Buffer(field.nodes.clone())),
            None => function
                .with_uniform(5, &FieldGeometry::uncorrected(geometry))
                .with_storage(4, bytemuck::bytes_of(&[1f32; 4]).to_vec()),
        })
    }

    pub fn validate_matrix(&self, matrix: DMat3, source_gain: f64) -> Result<(), Error> {
        let (_, max) = self.bounds;
        // Camera gains execute before the matrix, so small coefficients cannot rescue overflow.
        if max.max_element() * source_gain > f32::MAX as f64 / 16. {
            return Err(Error::Gpu(
                "corrected camera values exceed the f32 range before matrix conversion".into(),
            ));
        }
        CameraMatrix::new(matrix * DMat3::from_diagonal(max))?;
        if source_gain > 1. {
            CameraMatrix::new(matrix * source_gain * DMat3::from_diagonal(max))?;
        }
        Ok(())
    }
}

pub(crate) fn shader() -> String {
    [
        coordinates::FUNCTIONS,
        include_str!("flat_field/bindings.wgsl"),
        include_str!("flat_field/field.wgsl"),
    ]
    .join("\n")
}

#[cfg(all(
    feature = "gpu",
    feature = "raw",
    feature = "project",
    feature = "render"
))]
pub(crate) fn gathered(
    source: crate::evaluation::Value,
    field: Option<&GpuFlatField>,
    origins: &[[u32; 2]],
    patch: [u32; 2],
) -> Result<crate::evaluation::Value, Error> {
    let code = [shader().as_str(), include_str!("flat_field/gathered.wgsl")].join("\n");
    let function = Function::new(code, "gathered_camera_light")
        .with_storage(18, bytemuck::cast_slice(origins).to_vec())
        .with_uniform(19, &[patch[0], patch[1], 0u32, 0u32]);
    Ok(crate::evaluation::pointwise(
        source,
        GpuFlatField::bind(field, Mapping::Originals, function)?,
    ))
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub(crate) struct FieldGeometry {
    support: [u32; 4],
    grid: [u32; 4],
    source: SourceCoordinates,
}

impl FieldGeometry {
    fn uncorrected(source: Option<SourceGeometry>) -> Self {
        Self {
            support: [0; 4],
            grid: [0; 4],
            source: SourceCoordinates::new(source),
        }
    }

    fn new(field: &GpuFlatField, source: Option<SourceGeometry>) -> Self {
        let grid = field.field.size();
        Self {
            support: field.field.area(),
            grid: [
                grid[0] as u32,
                grid[1] as u32,
                1,
                crate::flat_field::FALLOFF_DIVISOR,
            ],
            source: SourceCoordinates::new(source),
        }
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;
    use crate::{
        photographic::camera::ProcessingSource, photographic::graph::test_support::CameraFixture,
        photographic::parameters::ProcessingParameters,
    };

    #[test]
    fn resident_flat_field_uses_original_pixel_centres_before_camera_colour_conversion() {
        pollster::block_on(async {
            let adapter = crate::gpu::instance()
                .request_adapter(&Default::default())
                .await
                .unwrap();
            let (device, queue) =
                crate::gpu::submission::request_device(&adapter, &Default::default())
                    .await
                    .unwrap();

            // Red peaks at the middle column rather than interpolating between the outer
            // corners. Green and blue gains at fractional (u,v) are 1+v and 1+uv.
            let field = FlatField::from_nodes(
                [101, 203, 4, 4],
                [3, 2],
                vec![
                    DVec3::ONE,
                    DVec3::new(3., 1., 1.),
                    DVec3::ONE,
                    DVec3::new(1., 2., 1.),
                    DVec3::new(3., 2., 1.5),
                    DVec3::new(1., 2., 2.),
                ],
            )
            .unwrap();
            let field = Arc::new(GpuFlatField::new(&device, Arc::new(field)).unwrap());
            assert_eq!(field.byte_len(), 5 * 4 * 3 * size_of::<f32>() as u64);

            // A 4×4 resident raster samples every second original pixel. Its four inner
            // centres are at 3/8 and 7/8 of the support on each axis; the border is outside.
            let geometry = SourceGeometry::new([99, 201, 8, 8], [4, 4]).unwrap();
            let matrix = DMat3::from_cols(DVec3::Y, DVec3::Z, DVec3::X);
            let source = ProcessingSource::new(
                &device,
                &[[65535, 21845, 43690, 0]; 16],
                matrix,
                Some(geometry),
            )
            .unwrap();
            let output = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("corrected inspection pixels"),
                size: 16 * 16,
                usage: wgpu::BufferUsages::STORAGE
                    | wgpu::BufferUsages::COPY_SRC
                    | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let camera = CameraFixture::new(&device).await.unwrap();
            let mut encoder = device.create_command_encoder(&Default::default());
            camera.encode_with_field(
                &device,
                &mut encoder,
                &source,
                &output,
                ProcessingParameters::source(),
                Some(field),
            );
            queue.submit([encoder.finish()]);

            let pixels = crate::evaluation_gpu::read_rgba32f(&device, &queue, &output);
            assert_eq!(pixels.len(), 16);
            for (index, pixel) in pixels.iter().enumerate() {
                // The outside centres lie 1/8 and 3/8 beyond the edge. With a
                // 1/16 reach their effective distances are 1/24 and 3/56.
                let positions: [f32; 4] = [-1. / 24., 0.375, 0.875, 1. + 3. / 56.];
                let u = positions[index % 4];
                let v = positions[index / 4];
                let r = 1. + 4. * u.min(1. - u);
                let g = 1. + v;
                // At corners extend the tangent plane, not the mixed uv term.
                let b = 1. + u * v - (u - u.clamp(0., 1.)) * (v - v.clamp(0., 1.));
                // Camera RGB is [1, 1/3, 2/3]; the matrix maps corrected RGB to BRG.
                for (actual, expected) in pixel.iter().zip([2. * b / 3., r, g / 3.]) {
                    assert!(
                        (*actual - expected).abs() < 1e-6,
                        "pixel {index}: {pixel:?}"
                    );
                }
                assert_eq!(pixel[3], 0.);
            }
        });
    }
}
