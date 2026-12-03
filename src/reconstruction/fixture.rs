//! Supplied GPU samples for reconstruction arithmetic and output-sink tests.
use super::*;

pub(crate) fn supplied_mask(image: &Value, output: Rect, samples: Rect) -> Option<Vec<u32>> {
    let operation = image.operation_as::<Reconstruction>().unwrap();
    operation.support_mask(output, samples)
}

pub(crate) fn encode_supplied(
    context: &Context,
    encoder: &mut wgpu::CommandEncoder,
    (texture, working, from_texture, source_size): (&wgpu::Texture, &wgpu::Buffer, bool, [u32; 2]),
    pixels: &wgpu::Buffer,
    (region, mapping): (Rect, Mapping),
    support: Option<&[u32]>,
) -> Result<(), Error> {
    let input = Domain {
        bounds: Some(crate::evaluation::CellRegion::new([0, 0], source_size)),
        grid: Grid::axis_aligned([0.; 2], [1.; 2]),
    };
    let domain = Domain {
        bounds: Some(region),
        grid: Grid {
            origin: mapping.start,
            axes: mapping.axes,
            pitch: mapping.axes.map(|axis| axis[0].hypot(axis[1])),
            coverage: 1,
        },
    };
    let operation = Reconstruction {
        tiled: false,
        input,
        mapping,
        packed: mapping.packed(),
        coverage: 1,
        support: Some(Support {
            output: region,
            coverage: crate::coverage::Coverage::rectangle(
                crate::geometry::SourceRegion::try_from(input.finite().unwrap()).unwrap(),
            ),
        }),
    };
    let mut fragment = Fragment::default();
    let parameters = fragment.uniform(&[source_size[0], u32::from(from_texture), 0, 0]);
    let mut bindings = vec![
        (32, Binding::Shared(Shared::Buffer(working.clone()))),
        (
            33,
            Binding::Shared(Shared::Texture(texture.create_view(&Default::default()))),
        ),
        (34, parameters),
    ];
    let result = PlannedImage {
        domain,
        region,
        resource: fragment.resource(Storage::Input {
            slot: 0,
            bytes: pixels.size(),
            writable: true,
        }),
    };
    let geometry =
        fragment.uniform(&operation.geometry_parameters(region, region, input.finite().unwrap()));
    let code = Reconstruction::code(support.is_some());
    bindings.extend([(21, Binding::Write(result.resource)), (22, geometry)]);
    if let Some(bits) = support {
        bindings.push((
            25,
            Binding::Read(fragment.resource(Storage::Data(bytemuck::cast_slice(bits).into()))),
        ));
    }
    fragment.compute(code, "main", bindings, result.cells());
    context
        .encode_work(fragment, result, encoder, &[pixels])
        .map_err(Into::into)
}
