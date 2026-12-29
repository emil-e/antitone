//! Inverse lens mapping on the unrotated active-image lattice.

mod support;

use crate::evaluation::{
    Binding, CellRegion, Error, Fragment, PlannedImage, Storage, value::GpuRasterKernel,
};
use antitone_raw::{capture::Correction, lens::EmbeddedLensGeometry};
use std::sync::{Arc, OnceLock};

#[derive(Clone)]
pub(super) struct Lens {
    support: CellRegion,
    center: [f32; 2],
    radius: f32,
    map: Map,
}

#[derive(Clone)]
enum Map {
    // Radial scale offsets in RGB and independent source attenuation in W.
    Sampled {
        knots: Arc<[[f32; 4]]>,
        scales: usize,
        attenuation: usize,
    },
    #[cfg(feature = "dng-sdk")]
    Rectilinear {
        radial: [[f32; 4]; 3],
        tangential: [[f32; 2]; 3],
    },
}

impl Lens {
    pub(super) fn new(correction: &Correction, active: CellRegion) -> Result<Option<Self>, Error> {
        match correction {
            Correction::Radial(geometry) => {
                let lens = Self::sampled(geometry)?;
                if !active.contains_region(lens.support) {
                    return Err(Error::InvalidParameter(
                        "calibrated lens area exceeds active image",
                    ));
                }
                Ok(Some(lens))
            }
            #[cfg(feature = "dng-sdk")]
            Correction::Rectilinear(warp) => Self::rectilinear(warp, active),
            _ => Err(Error::InvalidParameter(
                "unsupported reconstructed camera correction",
            )),
        }
    }

    fn sampled(geometry: &EmbeddedLensGeometry) -> Result<Self, Error> {
        let support = super::region(geometry.original_area())?;
        let (center, radius) = geometry.radial_frame();
        let attenuation = geometry.attenuation_knots();
        let scales = geometry.scale_knots();
        let count = scales.len();
        let mut knots = vec![[0.; 4]; count.max(attenuation.len())];
        for (row, scale) in knots.iter_mut().zip(scales) {
            row[..3].copy_from_slice(&(scale - glam::DVec3::ONE).as_vec3().to_array());
        }
        for (row, &value) in knots.iter_mut().zip(attenuation) {
            row[3] = value as f32;
        }
        Ok(Self {
            support,
            center: center.as_vec2().to_array(),
            radius: radius as f32,
            map: Map::Sampled {
                knots: knots.into(),
                scales: count,
                attenuation: attenuation.len(),
            },
        })
    }

    #[cfg(feature = "dng-sdk")]
    fn rectilinear(
        warp: &antitone_raw::dng::Warp,
        active: CellRegion,
    ) -> Result<Option<Self>, Error> {
        if warp.coefficients == [[1., 0., 0., 0., 0., 0.]; 3] {
            return Ok(None);
        }
        // DNG WarpRectilinear locates the centre relative to the active bounds,
        // not the default crop or the last sample. The decoder admits square pixels.
        let size = glam::DVec2::new(active.width as f64, active.height as f64);
        let center = size * glam::DVec2::from_array(warp.center);
        let radius = center.max(size - center).length();
        let radial = warp
            .coefficients
            .map(|[a, b, c, d, _, _]| [a - 1., b, c, d].map(|v| v as f32));
        let tangential = warp
            .coefficients
            .map(|[_, _, _, _, p, q]| [p as f32, q as f32]);
        // Keep even the absolute sum representable before cancellation in the shader.
        let magnitude = warp
            .coefficients
            .iter()
            .flatten()
            .map(|v| v.abs())
            .sum::<f64>();
        if radius * (1. + 4. * magnitude) >= f64::from(f32::MAX) {
            return Err(Error::InvalidParameter(
                "lens displacement exceeds shader range",
            ));
        }
        Ok(Some(Self {
            support: active,
            center: center.as_vec2().to_array(),
            radius: radius as f32,
            map: Map::Rectilinear { radial, tangential },
        }))
    }
}

#[derive(Clone, Copy, Default, bytemuck::Pod, bytemuck::Zeroable)]
#[repr(C)]
struct Parameters {
    input: [u32; 4],
    output: [u32; 4],
    support: [u32; 4],
    center: [f32; 2],
    radius: f32,
    scales: u32,
    attenuation: u32,
    padding: [u32; 3],
}

impl GpuRasterKernel for Lens {
    fn lower(
        &self,
        fragment: &mut Fragment,
        inputs: &[PlannedImage],
        output: PlannedImage,
    ) -> Result<(), Error> {
        let [input] = inputs else {
            return Err(Error::InvalidParameter(
                "expected reconstructed camera light",
            ));
        };
        let mut parameters = Parameters {
            input: input.region.packed(),
            output: output.region.packed(),
            support: self.support.packed(),
            center: self.center,
            radius: self.radius,
            ..Default::default()
        };
        let data = match &self.map {
            Map::Sampled {
                knots,
                scales,
                attenuation,
            } => {
                parameters.scales = *scales as u32;
                parameters.attenuation = *attenuation as u32;
                bytemuck::cast_slice(knots).into()
            }
            #[cfg(feature = "dng-sdk")]
            Map::Rectilinear { radial, tangential } => {
                let [r, g, b] = *radial;
                let [tr, tg, tb] = tangential.map(|[p, q]| [p, q, 0., 0.]);
                bytemuck::cast_slice(&[r, g, b, tr, tg, tb]).into()
            }
        };
        let table = fragment.resource(Storage::Data(data));
        let args = fragment.uniform(&parameters);
        static SHADER: OnceLock<Arc<str>> = OnceLock::new();
        let code = SHADER.get_or_init(|| include_str!("optics.wgsl").into());
        let shaded = (parameters.attenuation != 0 && parameters.scales != 0)
            .then(|| fragment.image(input.domain, input.region));
        let mut run = |entry, source, target, cells| {
            fragment.compute(
                code.clone(),
                entry,
                vec![
                    (0, args.clone()),
                    (1, Binding::Read(table)),
                    (2, Binding::Read(source)),
                    (3, Binding::Write(target)),
                ],
                cells,
            );
        };
        if let Some(shaded) = shaded {
            // Shade each original sample once, before the cubic taps mix it
            // with neighbours that have different gains.
            run("shade", input.resource, shaded.resource, input.cells());
            run("warp", shaded.resource, output.resource, output.cells());
        } else if parameters.attenuation != 0 {
            run("shade", input.resource, output.resource, output.cells());
        } else {
            run("warp", input.resource, output.resource, output.cells());
        }
        Ok(())
    }
}
