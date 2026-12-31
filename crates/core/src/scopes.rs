use crate::{
    Error,
    color::{ap1_to_cones, opponent_coordinates, white_balance_axes},
    processing::characteristic::MIDDLE_GREY,
    rendering::OutputTarget,
};
use glam::{DMat2, DMat3, DVec2, DVec3};

pub const BINS: u32 = 256;
pub const PLANE_LEN: usize = (BINS * BINS) as usize;
/// Scene vector half-extent at 1×, in oriented white balance units.
pub const SCENE_EXTENT: f64 = 1.;

/// Balance plot half-extents in stops from middle grey and raw WB coordinates.
pub const BALANCE_EV: f64 = 4.;
pub const BALANCE_WARMTH: f64 = 1.;
pub const BALANCE_TINT: f64 = 0.3;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Plot {
    #[default]
    Rgb,
    Luma,
    Vector,
    SceneVector,
    Balance,
}

impl Plot {
    pub fn is_vector(self) -> bool {
        matches!(self, Self::Vector | Self::SceneVector)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Basis {
    pub luma: DVec3,
    pub blue_direction: DVec2,
    pub extent: f64,
}

impl Basis {
    pub fn new(target: OutputTarget) -> Self {
        let matrix = target.rgb_to_xyz();
        let weights = DVec3::new(matrix.x_axis.y, matrix.y_axis.y, matrix.z_axis.y);
        let luma = weights / weights.element_sum();
        let chroma = |rgb: DVec3| {
            let y = luma.dot(rgb);
            DVec2::new(
                (rgb.z - y) / (2. * (1. - luma.z)),
                (rgb.x - y) / (2. * (1. - luma.x)),
            )
        };
        let blue_direction = chroma(DVec3::Z).normalize();
        let extent = references()
            .into_iter()
            .map(|(_, rgb)| chroma(rgb).length())
            .fold(0., f64::max)
            * 1.08;
        Self {
            luma,
            blue_direction,
            extent,
        }
    }

    /// Legacy positive-I, Q=0 hue projected as a target-native encoded-RGB heuristic, not
    /// NTSC colourimetry or a universal skin colour. See the scope contract for the convention.
    pub fn skin_reference_direction(self) -> DVec2 {
        let y = DVec3::new(0.299, 0.587, 0.114);
        let q = DVec3::new(0.2115, -0.5227, 0.3112);
        self.vector(y.cross(q)).normalize()
    }

    /// Right/up display coordinates; the scope raster performs the screen-y inversion.
    pub fn vector(self, channels: DVec3) -> DVec2 {
        let y = self.luma.dot(channels);
        let cb = (channels.z - y) / (2. * (1. - self.luma.z));
        let cr = (channels.x - y) / (2. * (1. - self.luma.x));
        DVec2::new(
            self.blue_direction.x * cb + self.blue_direction.y * cr,
            -self.blue_direction.y * cb + self.blue_direction.x * cr,
        )
    }
}

/// D60-normalized Bradford responses and the plotted log-opponent axes.
pub(crate) struct SceneBasis {
    pub cones: DMat3,
    pub log_axes: DMat2,
}

impl SceneBasis {
    pub fn balance() -> Self {
        let cones = ap1_to_cones();
        let white = cones * DVec3::ONE;
        Self {
            cones: DMat3::from_cols(
                cones.x_axis / white,
                cones.y_axis / white,
                cones.z_axis / white,
            ),
            // Subtracting the middle log response from all three leaves
            // opponent coordinates unchanged and removes the middle column.
            log_axes: DMat2::from_cols(
                opponent_coordinates(DVec3::X),
                opponent_coordinates(DVec3::Z),
            ),
        }
    }

    pub fn vectorscope() -> Self {
        let basis = Self::balance();
        Self {
            log_axes: white_balance_axes() * basis.log_axes,
            ..basis
        }
    }

    fn measure(&self, ap1: DVec3) -> Option<(DVec2, DVec3)> {
        // Normalized rows sum to one. Using differences from green
        // keeps neutrals exact, including on the centre-bin boundary.
        let cones = DVec3::splat(ap1.y)
            + self.cones.x_axis * (ap1.x - ap1.y)
            + self.cones.z_axis * (ap1.z - ap1.y);
        let represented = cones.as_vec3();
        if !represented.is_finite() || represented.min_element() <= 0. {
            return None;
        }
        let logs = cones.ln();
        let point = self.log_axes * DVec2::new(logs.x - logs.y, logs.z - logs.y);
        Some((point, logs))
    }
}

pub fn references() -> [(&'static str, DVec3); 6] {
    [
        ("R", DVec3::X),
        ("M", DVec3::new(1., 0., 1.)),
        ("B", DVec3::Z),
        ("C", DVec3::new(0., 1., 1.)),
        ("G", DVec3::Y),
        ("Y", DVec3::new(1., 1., 0.)),
    ]
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Settings {
    /// Current canvas target; scene measurements are independent of it.
    pub target: OutputTarget,
    pub plot: Plot,
    pub amplification: u32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            target: OutputTarget::DisplayP3,
            plot: Plot::Rgb,
            amplification: 1,
        }
    }
}

impl Settings {
    pub fn validate(self, size: [u32; 2]) -> Result<Self, Error> {
        let gain = if self.plot == Plot::Balance {
            1
        } else {
            self.amplification
        };
        validate_raster(size, gain)?;
        Ok(self)
    }

    pub fn half_extent(self) -> f64 {
        let extent = match self.plot {
            Plot::Balance => return BALANCE_EV,
            Plot::SceneVector => SCENE_EXTENT,
            _ => Basis::new(self.target).extent,
        };
        extent / f64::from(self.amplification)
    }
}

pub(crate) fn validate_raster(size: [u32; 2], amplification: u32) -> Result<(), Error> {
    if ![1, 2, 4, 8].contains(&amplification)
        || size[0].checked_mul(size[1]).is_none_or(|count| count == 0)
    {
        return Err(Error::InvalidParameter(
            "invalid scope raster or amplification",
        ));
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub valid: u32,
    /// Usable samples that fall outside every plane.
    pub outside: u32,
}

/// Scalar reference for a whole-frame raster with positive coverage in channel four.
/// Scene vectors and Balance take scene-linear AP1; display instruments take target-linear RGB.
pub fn reference(
    size: [u32; 2],
    linear: &[[f32; 4]],
    settings: Settings,
) -> Result<(Vec<u32>, [u32; BINS as usize], Counts), Error> {
    enum Sample {
        Vector(DVec2),
        Balance { ev: f64, coordinates: DVec2 },
        Waveform([f64; 4]),
    }

    settings.validate(size)?;
    if u64::from(size[0]) * u64::from(size[1]) != linear.len() as u64 {
        return Err(Error::InvalidParameter(
            "scope pixels do not match raster dimensions",
        ));
    }

    let target = settings.target;
    let peak = target.linear_peak();
    let basis = Basis::new(target);
    let scene = match settings.plot {
        Plot::Balance => Some(SceneBasis::balance()),
        Plot::SceneVector => Some(SceneBasis::vectorscope()),
        _ => None,
    };
    let half_extent = settings.half_extent();
    let display_channel = |linear: f64| {
        if target.is_hdr() {
            crate::photographic::stages::display_rendering::validate_channel(linear, peak)
                .map(|()| linear / peak)
        } else {
            target.encode(linear)
        }
    };
    let measure = |rgb: [f64; 3]| {
        if let Some(scene) = &scene {
            let (coordinates, logs) = scene.measure(DVec3::from_array(rgb))?;
            return Some(if settings.plot == Plot::Balance {
                let ev = (logs.element_sum() / 3. - MIDDLE_GREY.ln()) / std::f64::consts::LN_2;
                Sample::Balance { ev, coordinates }
            } else {
                Sample::Vector(coordinates)
            });
        }
        let [Ok(r), Ok(g), Ok(b)] = rgb.map(display_channel) else {
            return None;
        };
        let channels = DVec3::new(r, g, b);
        Some(if settings.plot == Plot::Vector {
            Sample::Vector(basis.vector(channels))
        } else {
            Sample::Waveform([r, g, b, basis.luma.dot(channels)])
        })
    };

    let mut bins = vec![0; PLANE_LEN * 4];
    let mut columns = [0; BINS as usize];
    let mut counts = Counts::default();
    for (i, &[r, g, b, coverage]) in linear.iter().enumerate() {
        if coverage <= 0. || coverage.is_nan() {
            continue;
        }
        let Some(sample) = measure([r, g, b].map(f64::from)) else {
            continue;
        };
        counts.valid += 1;
        let x = i as u32 % size[0];
        let column = ((x as f64 + 0.5) / size[0] as f64 * BINS as f64).floor() as usize;
        columns[column] += 1;
        match sample {
            Sample::Vector(vector) => {
                let point = vector / (2. * half_extent) + DVec2::splat(0.5);
                if point.min_element() < 0. || point.max_element() > 1. {
                    counts.outside += 1;
                } else {
                    let bx = bin(point.x);
                    let by = bin(1. - point.y);
                    bins[by * BINS as usize + bx] += 1;
                }
            }
            Sample::Balance { ev, coordinates } => {
                let axes = coordinates / DVec2::new(BALANCE_WARMTH, BALANCE_TINT);
                if ev.abs() > BALANCE_EV || axes.abs().min_element() > 1. {
                    counts.outside += 1;
                    continue;
                }
                let x = bin(0.5 + 0.5 * ev / BALANCE_EV);
                for (plane, axis) in axes.to_array().into_iter().enumerate() {
                    if axis.abs() <= 1. {
                        let y = bin(0.5 - 0.5 * axis);
                        bins[plane * PLANE_LEN + y * BINS as usize + x] += 1;
                    }
                }
            }
            Sample::Waveform(values) => {
                for (plane, value) in values.into_iter().enumerate() {
                    bins[plane * PLANE_LEN + bin(1. - value) * BINS as usize + column] += 1;
                }
            }
        }
    }
    Ok((bins, columns, counts))
}

fn bin(value: f64) -> usize {
    ((value * BINS as f64).floor() as usize).min(BINS as usize - 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scene_white_balance_translates_even_off_plot_colours_without_clamping() {
        use crate::color::{Balance, wb_matrix};

        let scene = SceneBasis::vectorscope();
        let vector = |ap1| scene.measure(ap1).unwrap().0;
        let balance = Balance {
            warmth: 0.6,
            tint: -0.3,
        };
        let wb = wb_matrix(balance).unwrap();
        let shift = vector(wb * DVec3::ONE);
        assert!(shift.x < -0.5);
        for ap1 in [
            DVec3::new(0.18, 0.21, 0.24),
            DVec3::new(2., 0.2, 0.2),
            DVec3::new(-0.4, 1., 1.),
        ] {
            let start = vector(ap1);
            let end = vector(wb * ap1);
            assert!((end - start - shift).length() < 1e-12);
        }
    }

    #[test]
    fn target_weights_neutrals_and_hue_directions() {
        for target in [OutputTarget::Srgb, OutputTarget::DisplayP3] {
            let basis = Basis::new(target);
            assert!((basis.luma.element_sum() - 1.).abs() < 1e-15);
            assert!(basis.luma.min_element() > 0.);
            for grey in [0., 0.01, 0.18, 0.5, 1.] {
                assert!(basis.vector(DVec3::splat(grey)).length() < 1e-15);
            }
            let blue = basis.vector(DVec3::Z);
            let yellow = basis.vector(DVec3::new(1., 1., 0.));
            assert!(blue.x > 0. && blue.y.abs() < 1e-15);
            assert!((yellow + blue).length() < 1e-15);
            let vertices = references().map(|(_, rgb)| basis.vector(rgb));
            for i in 0..6 {
                assert!(vertices[i].perp_dot(vertices[(i + 1) % 6]) < 0.);
                assert!(vertices[i].length() < basis.extent);
            }
        }
        let srgb = Basis::new(OutputTarget::Srgb);
        assert!((srgb.luma - DVec3::new(0.212639, 0.715169, 0.072192)).length() < 1e-6);
        let p3 = Basis::new(OutputTarget::DisplayP3);
        assert!((p3.luma - DVec3::new(0.228975, 0.691739, 0.079287)).length() < 1e-6);
        assert!((srgb.luma - p3.luma).length() > 0.01);
    }

    #[test]
    fn skin_reference_projects_positive_i_with_zero_q_in_each_native_basis() {
        for target in [OutputTarget::Srgb, OutputTarget::DisplayP3] {
            let basis = Basis::new(target);
            let direction = basis.skin_reference_direction();
            assert!((direction.length() - 1.).abs() < 1e-15);
            assert!(direction.x < 0. && direction.y > 0.);
            let red = basis.vector(DVec3::X);
            let yellow = basis.vector(DVec3::new(1., 1., 0.));
            assert!(red.perp_dot(direction) > 0. && direction.perp_dot(yellow) > 0.);
            // Independent Q=0 RGB fixtures; adding neutral or scaling chroma preserves the ray.
            for (r, b) in [(0.6, 0.39), (0.8, 0.2), (0.4, 0.3)] {
                let g = (0.2115 * r + 0.3112 * b) / 0.5227;
                let rgb = DVec3::new(r, g, b);
                assert!(DVec3::new(0.5959, -0.2746, -0.3213).dot(rgb) > 0.);
                assert!((basis.vector(rgb).normalize() - direction).length() < 1e-14);
            }
        }
        assert!(
            (Basis::new(OutputTarget::Srgb).skin_reference_direction()
                - Basis::new(OutputTarget::DisplayP3).skin_reference_direction())
            .length()
                > 1e-4
        );
    }

    #[test]
    fn whole_raster_columns_omit_unusable_samples_but_include_black_and_white() {
        let settings = Settings::default();
        let pixels = [
            [0., 0., 0., 1.],
            [1., 1., 1., 1.],
            [f32::NAN, 0., 0., 1.],
            [-0.1, 0., 0., 1.],
        ];
        let (bins, columns, counts) = reference([2, 2], &pixels, settings).unwrap();
        assert_eq!(
            counts,
            Counts {
                valid: 2,
                outside: 0
            }
        );
        assert_eq!(columns[64], 1);
        assert_eq!(columns[192], 1);
        for plane in bins.chunks(PLANE_LEN) {
            assert_eq!(plane.iter().sum::<u32>(), 2);
            assert_eq!(plane[255 * 256 + 64], 1);
            assert_eq!(plane[192], 1);
        }
        assert!(reference([0, 2], &[], settings).is_err());
        assert!(reference([u32::MAX, 2], &[], settings).is_err());
        assert!(reference([2, 2], &pixels[..3], settings).is_err());
    }

    #[test]
    fn amplification_rebins_around_neutral_and_keeps_offscreen_counts() {
        let pixels = [
            [0.2, 0.18, 0.18, 1.],
            [0.18, 0.18, 0.18, 1.],
            [1., 0., 0., 1.],
        ];
        for target in [OutputTarget::Srgb, OutputTarget::DisplayP3] {
            let low = Settings {
                target,
                plot: Plot::Vector,
                amplification: 1,
            };
            let high = Settings {
                amplification: 8,
                ..low
            };
            let (a, _, ca) = reference([3, 1], &pixels, low).unwrap();
            let (b, _, cb) = reference([3, 1], &pixels, high).unwrap();
            assert_eq!(ca.valid, cb.valid);
            assert_eq!(ca.outside, 0);
            assert_eq!(cb.outside, 1);
            assert_ne!(a, b);
            assert_eq!(a.iter().sum::<u32>() + ca.outside, ca.valid);
            assert_eq!(b.iter().sum::<u32>() + cb.outside, cb.valid);
        }
    }
}
