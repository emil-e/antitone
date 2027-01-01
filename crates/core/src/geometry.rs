//! Spatial coordinates and mappings shared by sampling, composition and presentation.
use crate::{Error, coverage::Coverage, crop::Crop};

pub use antitone_raw::Rect as SourceRegion;

/// Constrain an interactive selection to this region, including a one-pixel minimum.
pub fn clamped_selection(area: SourceRegion, start: SourcePoint, end: SourcePoint) -> SourceRegion {
    let x = (start.0[0].min(end.0[0]).floor() as u32).clamp(area.x, area.x + area.width - 1);
    let y = (start.0[1].min(end.0[1]).floor() as u32).clamp(area.y, area.y + area.height - 1);
    let right = (start.0[0].max(end.0[0]).ceil() as u32).clamp(x + 1, area.x + area.width);
    let bottom = (start.0[1].max(end.0[1]).ceil() as u32).clamp(y + 1, area.y + area.height);
    SourceRegion {
        x,
        y,
        width: right - x,
        height: bottom - y,
    }
}

#[cfg(feature = "gpu")]
pub fn cell_region(region: SourceRegion) -> Result<crate::evaluation::CellRegion, Error> {
    crate::evaluation::CellRegion::try_from([region.x, region.y, region.width, region.height])
        .map_err(Into::into)
}

#[cfg(feature = "gpu")]
pub fn source_region(region: crate::evaluation::CellRegion) -> Result<SourceRegion, Error> {
    Ok(SourceRegion::from(<[u32; 4]>::try_from(region)?))
}

/// A continuous position in original developed-source pixel-edge units.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "project", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "project", serde(transparent))]
pub struct SourcePoint(pub [f64; 2]);

impl std::hash::Hash for SourcePoint {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        for value in self.0 {
            crate::float_hash::f64(value, state);
        }
    }
}

/// A continuous position in the oriented full active area, before crop/straightening.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OrientedPoint(pub [f64; 2]);

/// A continuous position in the final composed frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FramePoint(pub [f64; 2]);

/// A continuous position in a declared raster grid, in pixel-edge units.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RasterPoint(pub [f64; 2]);

/// Exact nearest-centre sampling of an original source region onto a raster.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SourceRaster(antitone_capture::SampleGrid);

impl SourceRaster {
    pub fn new(region: SourceRegion, size: [u32; 2]) -> Result<Self, Error> {
        Ok(Self(antitone_capture::SampleGrid::new(region, size)?))
    }

    pub fn region(self) -> SourceRegion {
        self.0.region()
    }

    pub fn size(self) -> [u32; 2] {
        self.0.size()
    }

    pub fn source_point(self, point: RasterPoint) -> SourcePoint {
        SourcePoint([
            f64::from(self.0.region().x)
                + point.0[0] * f64::from(self.0.region().width) / f64::from(self.0.size()[0]),
            f64::from(self.0.region().y)
                + point.0[1] * f64::from(self.0.region().height) / f64::from(self.0.size()[1]),
        ])
    }

    pub fn raster_point(self, point: SourcePoint) -> RasterPoint {
        RasterPoint([
            (point.0[0] - f64::from(self.0.region().x)) * f64::from(self.0.size()[0])
                / f64::from(self.0.region().width),
            (point.0[1] - f64::from(self.0.region().y)) * f64::from(self.0.size()[1])
                / f64::from(self.0.region().height),
        ])
    }

    /// Selects an original integer source pixel, without floating-point rounding.
    pub fn source_pixel(self, pixel: [u32; 2]) -> Result<[u32; 2], Error> {
        Ok(self.0.source_pixel(pixel)?)
    }
}

/// Clockwise quarter-turn count; serialization rejects noncanonical values.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "project", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "project", serde(rename_all = "snake_case"))]
pub enum QuarterTurns {
    #[default]
    Zero,
    One,
    Two,
    Three,
}

impl QuarterTurns {
    fn clockwise(self) -> Self {
        match self {
            Self::Zero => Self::One,
            Self::One => Self::Two,
            Self::Two => Self::Three,
            Self::Three => Self::Zero,
        }
    }

    fn counterclockwise(self) -> Self {
        match self {
            Self::Zero => Self::Three,
            Self::One => Self::Zero,
            Self::Two => Self::One,
            Self::Three => Self::Two,
        }
    }

    fn size(self, size: [u32; 2]) -> [u32; 2] {
        match self {
            Self::One | Self::Three => [size[1], size[0]],
            _ => size,
        }
    }

    fn apply(self, [x, y]: [f64; 2], [width, height]: [u32; 2]) -> [f64; 2] {
        match self {
            Self::Zero => [x, y],
            Self::One => [f64::from(height) - y, x],
            Self::Two => [f64::from(width) - x, f64::from(height) - y],
            Self::Three => [y, f64::from(width) - x],
        }
    }

    fn inverse(self) -> Self {
        match self {
            Self::One => Self::Three,
            Self::Three => Self::One,
            _ => self,
        }
    }
}

/// Clockwise quarter-turns followed by flips in the resulting axes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "project", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "project", serde(deny_unknown_fields))]
pub struct Orientation {
    pub turns: QuarterTurns,
    pub flip_horizontal: bool,
    pub flip_vertical: bool,
}

impl Orientation {
    pub fn is_identity(&self) -> bool {
        self.turns == QuarterTurns::Zero && !self.flip_horizontal && !self.flip_vertical
    }

    fn reflect(self, [x, y]: [f64; 2], [width, height]: [u32; 2]) -> [f64; 2] {
        [
            if self.flip_horizontal {
                f64::from(width) - x
            } else {
                x
            },
            if self.flip_vertical {
                f64::from(height) - y
            } else {
                y
            },
        ]
    }

    fn apply(self, point: [f64; 2], size: [u32; 2]) -> [f64; 2] {
        self.reflect(self.turns.apply(point, size), self.turns.size(size))
    }

    fn unapply(self, point: [f64; 2], size: [u32; 2]) -> [f64; 2] {
        let turned = self.turns.size(size);
        self.turns
            .inverse()
            .apply(self.reflect(point, turned), turned)
    }

    /// Rotates the already oriented image; displayed-axis flips change axes on a turn.
    pub fn turn_clockwise(&mut self) {
        self.turns = self.turns.clockwise();
        std::mem::swap(&mut self.flip_horizontal, &mut self.flip_vertical);
    }

    pub fn turn_counterclockwise(&mut self) {
        self.turns = self.turns.counterclockwise();
        std::mem::swap(&mut self.flip_horizontal, &mut self.flip_vertical);
    }
}

/// Active-source mapping in scan-then-photo order. Coordinates are not clamped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SourceOrientation {
    area: SourceRegion,
    scan: Orientation,
    photo: Orientation,
}

impl SourceOrientation {
    pub fn new(area: SourceRegion, scan: Orientation, photo: Orientation) -> Result<Self, Error> {
        Ok(Self {
            area: area.validate()?,
            scan,
            photo,
        })
    }

    pub fn area(self) -> SourceRegion {
        self.area
    }

    pub fn size(self) -> [u32; 2] {
        self.size_for([self.area.width, self.area.height])
    }

    fn size_for(self, size: [u32; 2]) -> [u32; 2] {
        self.photo.turns.size(self.scan.turns.size(size))
    }

    fn apply(self, local: [f64; 2], size: [u32; 2]) -> [f64; 2] {
        let scanned = self.scan.apply(local, size);
        self.photo.apply(scanned, self.scan.turns.size(size))
    }

    fn unapply(self, point: [f64; 2], size: [u32; 2]) -> [f64; 2] {
        let scanned = self.photo.unapply(point, self.scan.turns.size(size));
        self.scan.unapply(scanned, size)
    }

    pub fn source_to_oriented(self, point: SourcePoint) -> OrientedPoint {
        let local = [
            point.0[0] - f64::from(self.area.x),
            point.0[1] - f64::from(self.area.y),
        ];
        OrientedPoint(self.apply(local, [self.area.width, self.area.height]))
    }

    pub fn oriented_to_source(self, point: OrientedPoint) -> SourcePoint {
        let local = self.unapply(point.0, [self.area.width, self.area.height]);
        SourcePoint([
            local[0] + f64::from(self.area.x),
            local[1] + f64::from(self.area.y),
        ])
    }
}

/// Source-anchored frame followed by exact orientation; selected source content stays immutable.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Composition {
    orientation: SourceOrientation,
    crop: Crop,
}

impl Composition {
    pub fn new(area: SourceRegion, scan: Orientation, photo: Orientation) -> Result<Self, Error> {
        Self::with_crop(area, scan, photo, None)
    }

    pub fn with_crop(
        area: SourceRegion,
        scan: Orientation,
        photo: Orientation,
        crop: Option<Crop>,
    ) -> Result<Self, Error> {
        let orientation = SourceOrientation::new(area, scan, photo)?;
        let crop = crop.unwrap_or(Crop::from_region(area));
        crop.region(area)?;
        Ok(Self { orientation, crop })
    }

    pub fn area(self) -> SourceRegion {
        self.orientation.area()
    }

    pub fn region(self) -> SourceRegion {
        self.crop
            .region(self.area())
            .expect("validated composition coverage")
    }

    pub fn size(self) -> [u32; 2] {
        self.orientation.size_for(self.crop.size)
    }

    pub fn crop(self) -> Crop {
        self.crop
    }

    /// Replace framing while preserving the source and exact orientation.
    pub fn cropped(self, crop: Crop) -> Result<Self, Error> {
        crop.region(self.area())?;
        Ok(Self { crop, ..self })
    }

    pub fn uncropped(self) -> Self {
        Self {
            crop: Crop::from_region(self.area()),
            ..self
        }
    }

    pub fn is_exact(self) -> bool {
        self.crop.angle == 0.
    }

    /// Reflection changes the sign of a displayed image-under-frame straighten action.
    pub fn handedness(self) -> f64 {
        let scan = self.orientation.scan;
        let photo = self.orientation.photo;
        if scan.flip_horizontal ^ scan.flip_vertical ^ photo.flip_horizontal ^ photo.flip_vertical {
            -1.
        } else {
            1.
        }
    }

    pub fn source_to_frame(self, point: SourcePoint) -> FramePoint {
        let local = self.crop.local_point(point);
        FramePoint(self.orientation.apply(local, self.crop.size))
    }

    pub fn frame_to_source(self, point: FramePoint) -> SourcePoint {
        self.crop
            .source_point(self.orientation.unapply(point.0, self.crop.size))
    }

    pub fn coverage(self, min: FramePoint, max: FramePoint) -> Result<Coverage, Error> {
        Coverage::new(
            [
                min,
                FramePoint([max.0[0], min.0[1]]),
                max,
                FramePoint([min.0[0], max.0[1]]),
            ]
            .map(|p| self.frame_to_source(p)),
        )
    }

    /// Snaps a frame-aligned crop proposal to source edges and constrains its coverage.
    pub fn crop_from_frame(self, min: FramePoint, max: FramePoint) -> Crop {
        let extent = std::array::from_fn::<_, 2, _>(|axis| {
            (max.0[axis] - min.0[axis]).abs().round().max(1.) as u32
        });
        let dimensions = self.size();
        let center = self
            .frame_to_source(FramePoint(std::array::from_fn(|i| {
                if min.0[i] == 0. {
                    f64::from(extent[i]) * 0.5
                } else if max.0[i] == f64::from(dimensions[i]) {
                    max.0[i] - f64::from(extent[i]) * 0.5
                } else {
                    (min.0[i] + max.0[i]) * 0.5
                }
            })))
            .0;
        let mut size = self.orientation.size_for(extent);
        if self.is_exact() {
            let scale = (f64::from(self.area().width) / f64::from(size[0]))
                .min(f64::from(self.area().height) / f64::from(size[1]))
                .min(1.);
            size = size.map(|v| (f64::from(v) * scale).round().max(1.) as u32);
        }
        Crop {
            center,
            size,
            angle: self.crop.angle,
        }
        .constrained(self.area())
        .expect("validated basis admits a positive frame")
    }

    /// Exact output-to-source pixel permutation, including the active-area origin.
    pub fn source_pixel(self, pixel: [u32; 2]) -> Result<[u32; 2], Error> {
        let size = self.size();
        if !self.is_exact() {
            return Err(Error::InvalidParameter(
                "rotated composition requires coverage reconstruction",
            ));
        }
        if pixel[0] >= size[0] || pixel[1] >= size[1] {
            return Err(Error::InvalidParameter("pixel outside composed frame"));
        }
        let point = self.frame_to_source(FramePoint([
            f64::from(pixel[0]) + 0.5,
            f64::from(pixel[1]) + 0.5,
        ]));
        Ok([point.0[0].floor() as u32, point.0[1].floor() as u32])
    }

    /// Converts an axis-aligned frame rectangle into source-texture UV coordinates.
    pub fn texture_mapping(
        self,
        min: FramePoint,
        max: FramePoint,
        sampled: SourceRegion,
    ) -> TextureMapping {
        let normalize = |point: FramePoint| {
            let source = self.frame_to_source(point);
            [
                (source.0[0] - f64::from(sampled.x)) / f64::from(sampled.width),
                (source.0[1] - f64::from(sampled.y)) / f64::from(sampled.height),
            ]
        };
        let origin = normalize(min);
        let right = normalize(FramePoint([max.0[0], min.0[1]]));
        let bottom = normalize(FramePoint([min.0[0], max.0[1]]));
        TextureMapping {
            origin: origin.map(|v| v as f32),
            x_axis: std::array::from_fn(|i| (right[i] - origin[i]) as f32),
            y_axis: std::array::from_fn(|i| (bottom[i] - origin[i]) as f32),
        }
    }
}

/// Affine normalized texture adapter: origin + u*x_axis + v*y_axis.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextureMapping {
    pub origin: [f32; 2],
    pub x_axis: [f32; 2],
    pub y_axis: [f32; 2],
}

impl TextureMapping {
    pub const IDENTITY: Self = Self {
        origin: [0., 0.],
        x_axis: [1., 0.],
        y_axis: [0., 1.],
    };
}

impl From<[f32; 4]> for TextureMapping {
    fn from([x, y, width, height]: [f32; 4]) -> Self {
        Self {
            origin: [x, y],
            x_axis: [width, 0.],
            y_axis: [0., height],
        }
    }
}

#[cfg(test)]
mod tests;
