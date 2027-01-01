//! Camera measurements and the facts needed to interpret them. Neither inspection nor
//! decoding chooses a photographic white balance or retains a native decoder.

use std::path::Path;

use glam::DMat3;

use crate::{Error, Rect, acquisition::Acquisition, lens::EmbeddedLensGeometry};

#[cfg(feature = "dng-sdk")]
mod dng;
mod libraw;

pub fn inspect(path: &Path) -> Result<Header, Error> {
    #[cfg(feature = "dng-sdk")]
    if super::declares_dng(path)? {
        return dng::inspect(path);
    }
    libraw::inspect(path)
}

/// Read the same header and a bounded camera preview, without unpacking the sensor.
pub fn embedded_thumbnail(
    path: &Path,
    preferred_edge: u32,
) -> Result<(Header, Option<crate::EmbeddedThumbnail>), Error> {
    #[cfg(feature = "dng-sdk")]
    if super::declares_dng(path)? {
        let header = dng::inspect(path)?;
        let thumbnail = dng::thumbnail(path, header.capture_flip()?, preferred_edge)?;
        return Ok((header, thumbnail));
    }
    let mut decoder = super::LibRawHandle::open(path)?;
    Ok((
        libraw::header(&decoder)?,
        decoder.thumbnail(preferred_edge)?,
    ))
}

pub fn decode(path: &Path) -> Result<Capture, Error> {
    Decode::new(path)?.run(1)
}

/// Resolve the decoder on a worker before reserving the serialized SDK lane.
/// This holds only a locator and routing decision, never an open decoder.
pub struct Decode {
    path: std::path::PathBuf,
    sdk: bool,
}

impl Decode {
    pub fn new(path: &Path) -> Result<Self, Error> {
        #[cfg(feature = "dng-sdk")]
        let sdk = super::declares_dng(path)?;
        #[cfg(not(feature = "dng-sdk"))]
        let sdk = false;
        Ok(Self {
            path: path.to_owned(),
            sdk,
        })
    }

    pub fn uses_sdk(&self) -> bool {
        self.sdk
    }

    /// Divide the native thread allowance among concurrent LibRaw calls.
    pub fn run(self, share: usize) -> Result<Capture, Error> {
        #[cfg(feature = "dng-sdk")]
        if self.sdk {
            return dng::decode(&self.path);
        }
        libraw::decode(&self.path, share)
    }
}

/// The same framing and colour information is available without unpacking the sensor.
pub struct Header {
    pub make: String,
    pub model: String,
    pub date_time_original: [u8; 19],
    pub geometry: Geometry,
    pub colour: Colour,
    pub acquisition: Acquisition,
    pub corrections: Corrections,
}

impl Header {
    pub fn capture_flip(&self) -> Result<i32, Error> {
        super::libraw_flip_from_tiff(self.geometry.exif_orientation)
    }

    /// Unoriented photographic frame on the active-area lattice. Embedded radial
    /// maps can trim the camera crop to keep every channel inside calibrated support.
    pub fn developed_area(&self) -> Rect {
        match self.corrections.reconstructed.as_slice() {
            [Correction::Radial(lens)] => lens.output_area(),
            _ => self.geometry.crop,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Geometry {
    /// Dimensions of the stored measurement raster, including any inactive margins.
    pub raster: [u32; 2],
    /// Usable sensor support in measurement coordinates.
    pub active: Rect,
    /// Intended frame relative to the active origin, before orientation.
    pub crop: Rect,
    pub exif_orientation: u32,
}

/// A fixed camera characterization or a profile with illuminant-dependent transforms.
/// The fixed matrix consumes balanced RGB. Profile transforms include their own gains.
pub enum Colour {
    Matrix {
        to_linear_srgb: DMat3,
        daylight: Option<[f64; 3]>,
        as_shot: Option<[f64; 3]>,
    },
    #[cfg(feature = "dng-sdk")]
    Profile(Box<antitone_dng_sdk::Profile>),
}

impl Colour {
    /// Green-relative gains for reconstruction. A viewing white alone is not a sensor neutral.
    pub fn capture_balance(&self) -> Option<[f64; 3]> {
        match self {
            Self::Matrix { as_shot, .. } => *as_shot,
            #[cfg(feature = "dng-sdk")]
            Self::Profile(profile) => {
                let shot = profile.as_shot?;
                match shot.white {
                    antitone_dng_sdk::CaptureWhite::Neutral(_) => Some(green_relative(shot.gains)),
                    antitone_dng_sdk::CaptureWhite::WhiteXY(_) => None,
                }
            }
        }
    }
}

fn green_relative([r, g, b]: [f64; 3]) -> [f64; 3] {
    [r / g, 1., b / g]
}

/// Corrections within each group retain their declared order. Only the first group
/// addresses the full measurement raster; the others use the active image origin.
#[derive(Default)]
pub struct Corrections {
    pub recorded: Vec<Correction>,
    pub linear: Vec<Correction>,
    pub reconstructed: Vec<Correction>,
}

pub enum Correction {
    Radial(EmbeddedLensGeometry),
    #[cfg(feature = "dng-sdk")]
    GainMap(antitone_dng_sdk::GainMap),
    #[cfg(feature = "dng-sdk")]
    Rectilinear(antitone_dng_sdk::Warp),
    BadPixelMarker {
        marker: u16,
        phase: u32,
    },
    BadPixels {
        phase: u32,
        points: Vec<[u32; 2]>,
        rectangles: Vec<[u32; 4]>,
    },
}

pub struct Capture {
    header: Header,
    samples: Samples,
    calibration: Calibration,
}

impl Capture {
    pub fn header(&self) -> &Header {
        &self.header
    }

    pub fn samples(&self) -> &Samples {
        &self.samples
    }

    /// Captured data and backing allocations, excluding allocator and Arc bookkeeping.
    pub fn retained_bytes(&self) -> u64 {
        fn storage<T>(v: &Vec<T>) -> usize {
            v.capacity() * size_of::<T>()
        }
        let samples = match &self.samples {
            Samples::Mosaic { sites, pattern } => {
                size_of_val(&**sites) + size_of_val(&*pattern.cells)
            }
            Samples::CameraRgb(rgb) => size_of_val(&**rgb),
        };
        let calibration = &self.calibration;
        let mut bytes = size_of::<Self>()
            + samples
            + self.header.make.capacity()
            + self.header.model.capacity()
            + storage(&calibration.linearization)
            + storage(&calibration.levels)
            + storage(&calibration.column_black_delta)
            + storage(&calibration.row_black_delta);
        let corrections = &self.header.corrections;
        for group in [
            &corrections.recorded,
            &corrections.linear,
            &corrections.reconstructed,
        ] {
            bytes += storage(group);
            for correction in group {
                bytes += match correction {
                    Correction::Radial(lens) => lens.retained_bytes(),
                    Correction::BadPixelMarker { .. } => 0,
                    Correction::BadPixels {
                        points, rectangles, ..
                    } => storage(points) + storage(rectangles),
                    #[cfg(feature = "dng-sdk")]
                    Correction::GainMap(map) => storage(&map.values),
                    #[cfg(feature = "dng-sdk")]
                    Correction::Rectilinear(_) => 0,
                };
            }
        }
        #[cfg(feature = "dng-sdk")]
        if let Colour::Profile(profile) = &self.header.colour {
            bytes += size_of_val(&**profile)
                + storage(&profile.illuminants)
                + size_of_val(&*profile.tone_curve);
            let tables = profile
                .illuminants
                .iter()
                .filter_map(|i| i.hue_sat_map.as_ref())
                .chain(&profile.look_table);
            for map in tables {
                bytes += size_of_val(&*map.deltas);
            }
        }
        bytes as u64
    }

    pub fn calibration(&self) -> &Calibration {
        &self.calibration
    }
}

/// Tightly packed rows in sensor order. Camera RGB still needs radiometric calibration.
pub enum Samples {
    Mosaic {
        sites: Box<[u16]>,
        pattern: ColourFilterArray,
    },
    CameraRgb(Box<[[u16; 3]]>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Filter {
    Red,
    Green,
    Blue,
    SecondGreen,
}

impl Filter {
    /// Camera RGB channel, combining the two green populations.
    pub fn channel(self) -> usize {
        match self {
            Self::Red => 0,
            Self::Green | Self::SecondGreen => 1,
            Self::Blue => 2,
        }
    }
}

/// One repeating square, phased at (0, 0) of the stored raster, not at the crop.
#[derive(Debug)]
pub struct ColourFilterArray {
    period: u32,
    cells: Box<[Filter]>,
}

impl ColourFilterArray {
    fn new(period: u32, indices: &[u8]) -> Result<Self, Error> {
        let cells = indices
            .iter()
            .map(|&index| match index {
                0 => Ok(Filter::Red),
                1 => Ok(Filter::Green),
                2 => Ok(Filter::Blue),
                3 => Ok(Filter::SecondGreen),
                _ => Err(Error::Raw("unknown colour filter".into())),
            })
            .collect::<Result<_, _>>()?;
        Ok(Self { period, cells })
    }

    pub fn period(&self) -> u32 {
        self.period
    }

    pub fn at(&self, x: u32, y: u32) -> Filter {
        self.cells[((y % self.period) * self.period + x % self.period) as usize]
    }
}

/// Code levels after the optional linearization lookup, before any black subtraction.
#[derive(Clone, Copy, Debug)]
pub struct Levels {
    pub black: f64,
    pub white: f64,
    pub linear_limit: Option<LinearLimit>,
}

/// The upper bound for reliable colour, independent of the normalization white.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LinearLimit {
    /// An absolute linearized sensor code, before subtracting black.
    Code(f64),
    /// A fraction of the interval from the site's effective black to white.
    Fraction(f64),
}

pub struct Calibration {
    /// Ceiling for integer-domain corrections, independent of the sensor's nominal white.
    pub storage_max: u16,
    /// Empty for a linear response.
    pub linearization: Vec<u16>,
    /// The black pattern can repeat independently of the colour filters. Levels are
    /// row-major from the active origin, one per site or three interleaved for RGB.
    pub repeat: [u32; 2],
    pub levels: Vec<Levels>,
    pub column_black_delta: Vec<f64>,
    pub row_black_delta: Vec<f64>,
    /// Green-relative gains already present in the measurements.
    pub applied_balance: Option<[f64; 3]>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sony_fixture::{self, Order};

    #[test]
    fn owned_sites_survive_the_decoder_without_scaling_or_clipping_to_black() {
        fn authored(x: u32, y: u32) -> u16 {
            if x == 0 {
                257
            } else {
                (x * 220 + y * 31) as u16
            }
        }

        let file = sony_fixture::source_with_pixels(authored);
        let capture = decode(file.path()).unwrap();
        drop(file);
        fn shareable<T: Send + Sync + 'static>(_: &T) {}
        shareable(&capture);

        let Samples::Mosaic { sites, pattern } = capture.samples() else {
            panic!("expected mosaic");
        };
        assert_eq!(capture.header().geometry.raster, [64, 64]);
        assert_eq!(sites.len(), 64 * 64);
        for (i, &site) in sites.iter().enumerate() {
            assert_eq!(site, authored((i % 64) as u32, (i / 64) as u32));
        }
        assert_eq!(pattern.at(0, 0), Filter::Red);
        assert_eq!(pattern.at(1, 1), Filter::Blue);
        assert_ne!(pattern.at(0, 1), pattern.at(1, 0));
        assert!(
            capture
                .calibration()
                .levels
                .iter()
                .all(|l| l.black == 512. && l.white == 16383.)
        );
    }

    #[test]
    fn reduced_sony_keeps_decoder_black_and_applied_balance() {
        use crate::sony_ycc_fixture::{LUMINANCE, WB, source};

        let capture = decode(source().path()).unwrap();
        let Samples::CameraRgb(rgb) = capture.samples() else {
            panic!("expected RGB");
        };
        let calibration = capture.calibration();
        assert_eq!(rgb.len(), 128 * 64);
        assert_eq!(
            calibration.applied_balance,
            Some([WB[0] / WB[1], 1., WB[2] / WB[1]])
        );
        assert_eq!(
            capture.header().colour.capture_balance(),
            calibration.applied_balance
        );
        assert_eq!(calibration.levels.len(), 3);
        for level in &calibration.levels {
            assert_eq!(level.black, 1024.);
            assert_eq!(level.white, 17536.);
            assert_eq!(level.linear_limit, None);
        }
        for (index, &pixel) in rgb.iter().enumerate() {
            let tile = (index % 128) / 64;
            assert_eq!(pixel, [LUMINANCE[tile]; 3]);
        }
    }

    #[test]
    fn inspection_reports_optics_without_baking_them_into_the_samples() {
        let order = Order::Little;
        let file =
            sony_fixture::source_oriented(order, sony_fixture::profile_tags(order), false, true, 6);
        let inspected = inspect(file.path()).unwrap();
        let capture = decode(file.path()).unwrap();
        assert_eq!(inspected.geometry, capture.header().geometry);
        assert_eq!(inspected.geometry.exif_orientation, 6);
        assert!(matches!(
            inspected.corrections.reconstructed.as_slice(),
            [Correction::Radial(_)]
        ));
        let Samples::Mosaic { sites, .. } = capture.samples() else {
            panic!("expected mosaic")
        };
        assert_eq!(sites[0], 4000);
        assert_eq!(sites[65], 10000 + 31 + 17);
    }

    #[cfg(feature = "dng-sdk")]
    #[test]
    fn dng_mosaic_phase_uses_active_origin_not_default_crop() {
        use crate::dng_fixture::Fixture;
        let area = [3u32, 5, 59, 61]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect();
        let file = Fixture {
            extra: vec![(50829, 4, area)],
            marker: Some((20, 20, 5000)),
            omit_neutral: true,
            ..Fixture::default()
        }
        .write();
        let capture = decode(file.path()).unwrap();
        let header = capture.header();
        assert_eq!(inspect(file.path()).unwrap().geometry, header.geometry);
        assert_eq!(header.geometry.active, [5, 3, 56, 56].into());
        assert_eq!(header.geometry.crop, [3, 5, 48, 46].into());
        assert_eq!(header.colour.capture_balance(), None);
        let Samples::Mosaic { sites, pattern } = capture.samples() else {
            panic!("expected mosaic")
        };
        assert_eq!(sites.len(), 64 * 64);
        assert_eq!(capture.calibration().levels[0].white, 4160.);
        assert_eq!(sites[20 * 64 + 20], 5000);
        assert_eq!(pattern.at(5, 3), Filter::Red);
        assert_eq!(pattern.at(0, 0), Filter::Blue);
        assert_ne!(pattern.at(5, 4), pattern.at(6, 3));
    }

    #[cfg(feature = "dng-sdk")]
    #[test]
    fn linear_raw_keeps_response_separate_from_three_original_codes() {
        let file = crate::dng_fixture::Fixture::lossless_linear_rgb().write();
        let capture = decode(file.path()).unwrap();
        let Samples::CameraRgb(rgb) = capture.samples() else {
            panic!("expected RGB")
        };
        assert_eq!(rgb.len(), 64 * 64);
        assert_eq!(rgb[0], [256, 384, 512]);
        assert_eq!(capture.calibration().linearization[256], 1024);
        assert_eq!(capture.calibration().levels.len(), 3);
    }
}
