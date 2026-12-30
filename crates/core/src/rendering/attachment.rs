//! Convert calculated sample coverage to presentation opacity at the texture boundary.

use crate::evaluation::{Grid, TextureWrite};
#[cfg(all(test, feature = "raw", feature = "project"))]
use crate::{Error, evaluation::*};

pub(crate) fn pixels(grid: Grid) -> TextureWrite {
    TextureWrite {
        code: include_str!("attachment_pixel.wgsl"),
        parameter: u32::from(grid.coverage != 0),
    }
}

#[cfg(all(test, feature = "raw", feature = "project"))]
fn external(fragment: &mut Fragment, size: [u32; 2], writable: bool) -> PlannedImage {
    let bounds = CellRegion::new([0, 0], size);
    PlannedImage {
        domain: Domain {
            bounds: Some(bounds),
            grid: Grid::axis_aligned([0.; 2], [1.; 2]),
        },
        region: bounds,
        resource: fragment.resource(Storage::Input {
            slot: 0,
            bytes: u64::from(size[0]) * u64::from(size[1]) * 16,
            writable,
        }),
    }
}

#[cfg(all(test, feature = "raw", feature = "project"))]
pub(crate) fn present_sized(
    context: &Context,
    encoder: &mut wgpu::CommandEncoder,
    pixels: &wgpu::Buffer,
    source_size: [u32; 2],
    texture: &wgpu::Texture,
) -> Result<(), Error> {
    if source_size.contains(&0)
        || source_size[0] > texture.width()
        || source_size[1] > texture.height()
    {
        return Err(Error::InvalidParameter(
            "copy source differs from its texture",
        ));
    }
    if texture.format() != wgpu::TextureFormat::Rgba32Float {
        return Err(Error::InvalidParameter(
            "acquisition copy requires RGBA32 float storage",
        ));
    }
    if !texture
        .usage()
        .contains(wgpu::TextureUsages::STORAGE_BINDING)
    {
        return Err(Error::InvalidParameter(
            "acquisition copy requires a writable float texture",
        ));
    }

    let size = [texture.width(), texture.height()];
    let mut fragment = Fragment::default();
    let image = external(&mut fragment, source_size, false);
    let dimensions = fragment.uniform(&[source_size[0], source_size[1], 0u32, 0]);

    fragment.work.push(Work::Compute {
        code: concat!(
            include_str!("attachment_pixel.wgsl"),
            include_str!("copy_texture.wgsl")
        )
        .into(),
        entry: "main",
        bindings: vec![
            (0, Binding::Read(image.resource)),
            (2, dimensions),
            (
                1,
                Binding::Shared(Shared::StorageTexture(
                    texture.create_view(&Default::default()),
                )),
            ),
        ],
        groups: [size[0].div_ceil(8), size[1].div_ceil(8), 1],
        initialize: None,
        sampling_work: 1,
        unit_output: None,
    });
    context
        .encode_work(fragment, image, encoder, &[pixels])
        .map_err(Into::into)
}

#[cfg(all(test, feature = "raw", feature = "project"))]
mod tests {
    use super::*;
    use wgpu::util::DeviceExt;

    fn buffer(device: &wgpu::Device, values: &[[f32; 4]]) -> wgpu::Buffer {
        device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("acquisition test pixels"),
            contents: bytemuck::cast_slice(values),
            usage: wgpu::BufferUsages::STORAGE
                | wgpu::BufferUsages::COPY_SRC
                | wgpu::BufferUsages::COPY_DST,
        })
    }

    fn texture(device: &wgpu::Device, size: [u32; 2]) -> wgpu::Texture {
        device.create_texture(&wgpu::TextureDescriptor {
            label: Some("acquisition test texture"),
            size: wgpu::Extent3d {
                width: size[0],
                height: size[1],
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba32Float,
            usage: wgpu::TextureUsages::STORAGE_BINDING
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        })
    }

    #[test]
    fn partial_presentation_maps_coverage_clears_old_padding_and_preserves_supplied_pixels() {
        let (device, queue, renderer) = crate::photographic::test_support::render_context();
        let context = renderer.evaluation();
        let full = buffer(&device, &[[9., 9., 9., 8.]; 12]);
        let values = [
            [-0.5, 2., 0.25, 9.],
            [0.5, -1., 3., 12.],
            [1., 0., -2., 0.],
            [2., 0.5, 1., -1.],
        ];
        let expected = [
            [-0.5, 2., 0.25, 1.],
            [0.5, -1., 3., 1.],
            [0.; 4],
            [2., 0.5, 1., -1.],
        ];
        let source = buffer(&device, &values);
        let texture = texture(&device, [4, 3]);
        let output = buffer(&device, &[[0.; 4]; 48]);
        let mut encoder = device.create_command_encoder(&Default::default());
        present_sized(context, &mut encoder, &full, [4, 3], &texture).unwrap();
        present_sized(context, &mut encoder, &source, [2, 2], &texture).unwrap();
        encoder.copy_texture_to_buffer(
            texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &output,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(256),
                    rows_per_image: Some(3),
                },
            },
            wgpu::Extent3d {
                width: 4,
                height: 3,
                depth_or_array_layers: 1,
            },
        );
        context.submit(&queue, encoder, || false).unwrap().unwrap();
        let read = crate::evaluation_gpu::read_rgba32f(&device, &queue, &output);
        for y in 0..3 {
            for x in 0..4 {
                assert_eq!(
                    read[y * 16 + x],
                    if y < 2 && x < 2 {
                        expected[y * 2 + x]
                    } else {
                        [0.; 4]
                    }
                );
            }
        }
        assert_eq!(
            crate::evaluation_gpu::read_rgba32f(&device, &queue, &source),
            values
        );
    }
}
