//! Photographic stage order, reusable prefixes and quality variants.
//!
//! `photograph` orders the working stages; `display` adds optional output rendering.
//! Inspection branches before inversion; request routing and operation mathematics have separate owners.

use super::*;
#[cfg(all(feature = "render", feature = "raw", feature = "project"))]
pub(crate) mod preview;
#[cfg(all(feature = "render", feature = "raw", feature = "project"))]
use crate::frame_raster::FrameRaster;
use crate::photographic::stages::healing::operation as healing;
use crate::photographic::stages::interpretation::InputTransform;
use crate::photographic::stages::{
    grain::GrainResponse, halation::HalationParameters, image_mtf::ImageMtfParameters,
};
#[cfg(feature = "project")]
use crate::{image_recipe::ImageRecipe, photographic::stages::denoise};

#[cfg(all(
    test,
    feature = "gpu",
    feature = "raw",
    feature = "project",
    feature = "render"
))]
mod sequence_tests;
#[cfg(all(test, feature = "project", feature = "render"))]
mod tests;

/// Reconstruction onto the presentation grid in a physical-view graph.
#[derive(Clone, Copy)]
pub(crate) struct PresentationMapping {
    domain: Domain,
    scale: [f64; 2],
}

impl PresentationMapping {
    #[cfg(all(feature = "render", feature = "raw", feature = "project"))]
    pub(super) fn new(
        presentation: crate::frame_raster::FrameRaster,
        processing: crate::frame_raster::FrameRaster,
        coverage: u32,
    ) -> Self {
        Self {
            domain: view_domain(presentation, coverage),
            scale: std::array::from_fn(|i| {
                f64::from(processing.output[i]) / f64::from(presentation.output[i])
            }),
        }
    }

    pub(crate) fn compose(self, image: Value) -> Result<Value, Error> {
        if image.domain().same_grid(self.domain) {
            window(image, self.domain.finite()?).map_err(Into::into)
        } else {
            reconstruct_cells(image, self.domain, [0.; 2], self.scale)
        }
    }
}

#[cfg(feature = "project")]
fn require_original_cells(light: &Value, recipe: &ImageRecipe) -> Result<(), Error> {
    if light.domain().grid != Grid::axis_aligned([0.; 2], [1.; 2])
        || crate::geometry::source_region(light.domain().finite()?)?
            != recipe.neutral.binding.info().area.into()
    {
        return Err(Error::InvalidParameter(
            "recipe requires its original camera cells",
        ));
    }
    Ok(())
}

#[cfg(all(test, feature = "project"))]
fn recipe_basis(recipe: &ImageRecipe) -> glam::DMat3 {
    recipe.neutral.binding.info().transforms.unity
}

#[cfg(all(test, feature = "project"))]
pub(crate) fn original_camera(
    light: Value,
    field: Option<Arc<GpuFlatField>>,
    recipe: &ImageRecipe,
) -> Result<Value, Error> {
    require_original_cells(&light, recipe)?;
    require_field(field.as_ref(), recipe)?;
    validate_camera_range(glam::DMat3::IDENTITY, field.as_deref(), true)?;
    camera_image(light, field, Mapping::Originals)
}

#[cfg(feature = "project")]
pub(super) fn interpret(
    light: Value,
    field: Option<Arc<GpuFlatField>>,
    recipe: &ImageRecipe,
    mapping: Mapping,
    continuous: bool,
) -> Result<Value, Error> {
    if matches!(mapping, Mapping::Originals) {
        require_original_cells(&light, recipe)?;
    }
    if recipe.composition.area() != recipe.neutral.binding.info().area.into() {
        return Err(Error::InvalidParameter(
            "composition belongs to a different source grid",
        ));
    }
    let program = InputTransform::from_recipe(&recipe.neutral)?;
    require_field(field.as_ref(), recipe)?;
    program.validate_range(field.as_deref(), continuous)?;
    let corrected = camera_image(light, field, mapping)?;
    program.positive(corrected)
}

#[cfg(feature = "project")]
fn require_field(field: Option<&Arc<GpuFlatField>>, recipe: &ImageRecipe) -> Result<(), Error> {
    if recipe.neutral.correction() != field.map(|field| field.field()) {
        return Err(Error::Gpu(
            "recipe and GPU flat-field resources differ".into(),
        ));
    }
    Ok(())
}

/// Camera-light sampling and the point at which the photograph moves onto the
/// presentation grid are independent quality choices. Neither belongs to the recipe.
#[cfg(all(feature = "render", feature = "project", any(feature = "raw", test)))]
enum Camera<'a> {
    #[cfg(feature = "raw")]
    Capture(&'a crate::scan::CapturedSource),
    Proxy(&'a ProcessingSource, [u32; 2]),
    OriginalLight(Value),
}

#[cfg(all(feature = "render", feature = "project", any(feature = "raw", test)))]
#[derive(Clone, Copy)]
enum Finish {
    CameraGrid,
    #[cfg(feature = "raw")]
    View(FrameRaster),
}

#[cfg(all(feature = "render", feature = "project", any(feature = "raw", test)))]
#[derive(Clone, Copy)]
enum Endpoint<'a> {
    Unrepaired,
    Repaired,
    MeasuredBaseline,
    MeasuredGrade(&'a wgpu::Limits),
    Scene(&'a wgpu::Limits, Finish),
}

/// Compose only as far as the requested working result. Donor search and
/// measurements see the same defects as healing, never its replacements.
#[cfg(all(feature = "render", feature = "project", any(feature = "raw", test)))]
fn photograph(
    camera: Camera<'_>,
    field: Option<Arc<GpuFlatField>>,
    recipe: &ImageRecipe,
    endpoint: Endpoint<'_>,
) -> Result<Value, Error> {
    #[cfg(feature = "raw")]
    if let Endpoint::Scene(_, Finish::View(frame)) = endpoint
        && frame.composition.area() != recipe.composition.area()
    {
        return Err(Error::InvalidParameter(
            "frame belongs to a different source grid",
        ));
    }
    let (light, mapping, continuous) = match camera {
        #[cfg(feature = "raw")]
        Camera::Capture(source) => {
            recipe.neutral.require_source(source)?;
            let light = crate::photographic::camera::camera_source(source)?;
            (light, Mapping::Originals, true)
        }
        Camera::Proxy(source, layout) => {
            let raster = sampled_raster(source, recipe, layout)?;
            let light = resident::camera_light(source, raster)?;
            (
                light,
                Mapping::Resident(source.geometry()),
                source.continuous,
            )
        }
        Camera::OriginalLight(light) => (light, Mapping::Originals, true),
    };

    let unrepaired = interpret(light, field, recipe, mapping, continuous)?;
    let positive = match endpoint {
        Endpoint::Unrepaired | Endpoint::MeasuredBaseline | Endpoint::MeasuredGrade(_) => {
            unrepaired
        }
        Endpoint::Repaired | Endpoint::Scene(..) => match mapping {
            Mapping::Originals => healing::compose(unrepaired, &recipe.repairs)?,
            Mapping::Resident(_) => unrepaired,
        },
    };

    let input = match (endpoint, mapping) {
        (Endpoint::Scene(_, finish), Mapping::Originals) => {
            denoise_and_sample(positive, recipe, finish)?
        }
        #[cfg(feature = "raw")]
        (Endpoint::Scene(_, Finish::View(frame)), Mapping::Resident(_)) => {
            request::reconstruct_view_input(positive, frame)?
        }
        _ => positive,
    };

    let (limits, finish) = match endpoint {
        Endpoint::Unrepaired | Endpoint::Repaired => return Ok(input),
        Endpoint::MeasuredBaseline => return Grading::baseline_image(input, recipe.baseline),
        Endpoint::MeasuredGrade(limits) => (limits, Finish::CameraGrid),
        Endpoint::Scene(limits, finish) => (limits, finish),
    };
    let (grading, output) = match finish {
        Finish::CameraGrid => (recipe_grading(limits, recipe, mapping)?, None),
        #[cfg(feature = "raw")]
        Finish::View(frame) => view_grading(limits, recipe, frame, input.domain().grid.coverage)?,
    };
    let graded = grading.compose(input)?;
    if matches!(endpoint, Endpoint::MeasuredGrade(_)) {
        return Ok(graded);
    }

    let (grain, halation) = film_parameters(recipe)?;
    film_effects(graded, grain, halation, recipe.grain_seed, output)
}

#[cfg(all(feature = "render", feature = "project", any(feature = "raw", test)))]
fn denoise_and_sample(
    repaired: Value,
    recipe: &ImageRecipe,
    finish: Finish,
) -> Result<Value, Error> {
    let noise = recipe.noise_reduction().filter(|n| n.enabled());
    #[cfg(feature = "raw")]
    if let Finish::View(frame) = finish
        && let Some(settings) = noise
    {
        let [x, y] = frame.cell_pitch();
        if x * y >= 1. {
            // Reduced views estimate noise on the smaller grid. Enlarging first
            // would turn grain into correlated blocks, changing the noise spectrum.
            let sampled = reconstruct_for_denoise(repaired, frame)?;
            return denoise::apply(sampled, settings);
        }
    }
    let clean = match noise {
        Some(settings) => denoise::apply(repaired, settings)?,
        None => repaired,
    };
    match finish {
        Finish::CameraGrid => Ok(clean),
        #[cfg(feature = "raw")]
        Finish::View(frame) => reconstruct_neutral(clean, frame),
    }
}

#[cfg(all(feature = "render", feature = "raw", feature = "project"))]
pub(crate) fn donor_input(
    source: &crate::scan::CapturedSource,
    field: Option<Arc<GpuFlatField>>,
    recipe: &ImageRecipe,
) -> Result<Value, Error> {
    photograph(Camera::Capture(source), field, recipe, Endpoint::Unrepaired)
}

#[cfg(all(test, feature = "project", feature = "render"))]
pub(crate) fn original_unrepaired(
    light: Value,
    field: Option<Arc<GpuFlatField>>,
    recipe: &ImageRecipe,
) -> Result<Value, Error> {
    photograph(
        Camera::OriginalLight(light),
        field,
        recipe,
        Endpoint::Unrepaired,
    )
}

#[cfg(all(feature = "render", feature = "project", any(feature = "raw", test)))]
pub(crate) fn original_repaired(
    light: Value,
    field: Option<Arc<GpuFlatField>>,
    recipe: &ImageRecipe,
) -> Result<Value, Error> {
    photograph(
        Camera::OriginalLight(light),
        field,
        recipe,
        Endpoint::Repaired,
    )
}

/// Film baseline on unrepaired original cells, without admitting adjustment layers.
#[cfg(all(feature = "render", feature = "project", any(feature = "raw", test)))]
pub fn measured_baseline(
    light: Value,
    field: Option<Arc<GpuFlatField>>,
    recipe: &ImageRecipe,
) -> Result<Value, Error> {
    photograph(
        Camera::OriginalLight(light),
        field,
        recipe,
        Endpoint::MeasuredBaseline,
    )
}

/// The supplied grade on unrepaired original cells, before film effects.
#[cfg(all(feature = "render", feature = "project", any(feature = "raw", test)))]
pub fn measured_grade(
    limits: &wgpu::Limits,
    light: Value,
    field: Option<Arc<GpuFlatField>>,
    recipe: &ImageRecipe,
) -> Result<Value, Error> {
    photograph(
        Camera::OriginalLight(light),
        field,
        recipe,
        Endpoint::MeasuredGrade(limits),
    )
}

#[cfg(all(feature = "render", feature = "raw", feature = "project"))]
pub(crate) fn original_grid(
    limits: &wgpu::Limits,
    source: &crate::scan::CapturedSource,
    field: Option<Arc<GpuFlatField>>,
    recipe: &ImageRecipe,
) -> Result<Value, Error> {
    photograph(
        Camera::Capture(source),
        field,
        recipe,
        Endpoint::Scene(limits, Finish::CameraGrid),
    )
}

#[cfg(all(test, feature = "project", feature = "render"))]
pub(crate) fn original_grid_from_light(
    limits: &wgpu::Limits,
    light: Value,
    field: Option<Arc<GpuFlatField>>,
    recipe: &ImageRecipe,
) -> Result<Value, Error> {
    photograph(
        Camera::OriginalLight(light),
        field,
        recipe,
        Endpoint::Scene(limits, Finish::CameraGrid),
    )
}

#[cfg(all(feature = "render", feature = "project", any(feature = "raw", test)))]
pub(super) fn proxy_grid(
    limits: &wgpu::Limits,
    source: &ProcessingSource,
    layout: [u32; 2],
    field: Option<Arc<GpuFlatField>>,
    recipe: &ImageRecipe,
) -> Result<Value, Error> {
    photograph(
        Camera::Proxy(source, layout),
        field,
        recipe,
        Endpoint::Scene(limits, Finish::CameraGrid),
    )
}

#[cfg(all(feature = "render", feature = "raw", feature = "project"))]
pub(super) fn proxy_view(
    limits: &wgpu::Limits,
    source: &ProcessingSource,
    field: Option<Arc<GpuFlatField>>,
    recipe: &ImageRecipe,
    frame: FrameRaster,
) -> Result<Value, Error> {
    let geometry = source
        .geometry()
        .ok_or_else(|| Error::Gpu("preview source has no geometry".into()))?;
    if geometry.region() != frame.composition.area() {
        return Err(Error::Gpu(
            "preview source geometry differs from the view frame".into(),
        ));
    }
    photograph(
        Camera::Proxy(source, geometry.size()),
        field,
        recipe,
        Endpoint::Scene(limits, Finish::View(frame)),
    )
}

#[cfg(feature = "project")]
fn recipe_grading(
    limits: &wgpu::Limits,
    recipe: &ImageRecipe,
    mapping: Mapping,
) -> Result<Grading, Error> {
    let area = recipe.neutral.binding.info().area.into();
    let mut grading = Grading::new(limits, recipe.baseline, recipe.grade.clone(), area)?;
    if let Mapping::Resident(geometry) = mapping {
        grading.require_geometry(geometry)?;
        if let Some(geometry) = geometry.filter(|geometry| geometry.is_pair())
            && geometry.regions().any(|region| {
                region.x < area.x
                    || region.y < area.y
                    || region.x >= area.x + area.width
                    || region.y >= area.y + area.height
            })
        {
            return Err(Error::Gpu(
                "composed input and source geometry regions differ".into(),
            ));
        }
        grading = grading.with_camera_coordinates(geometry);
    }
    Ok(grading)
}

#[cfg(all(test, feature = "render", feature = "raw", feature = "project"))]
fn physical_view(
    limits: &wgpu::Limits,
    light: Value,
    field: Option<Arc<GpuFlatField>>,
    recipe: &ImageRecipe,
    frame: FrameRaster,
) -> Result<Value, Error> {
    photograph(
        Camera::OriginalLight(light),
        field,
        recipe,
        Endpoint::Scene(limits, Finish::View(frame)),
    )
}

#[cfg(all(feature = "render", feature = "raw", feature = "project"))]
pub(crate) fn original_view(
    limits: &wgpu::Limits,
    source: &crate::scan::CapturedSource,
    field: Option<Arc<GpuFlatField>>,
    recipe: &ImageRecipe,
    frame: FrameRaster,
) -> Result<Value, Error> {
    photograph(
        Camera::Capture(source),
        field,
        recipe,
        Endpoint::Scene(limits, Finish::View(frame)),
    )
}

#[cfg(all(feature = "render", feature = "project", any(feature = "raw", test)))]
fn sampled_raster(
    source: &ProcessingSource,
    recipe: &ImageRecipe,
    layout: [u32; 2],
) -> Result<crate::photographic::raster::Raster, Error> {
    if source.camera_matrix() != recipe.neutral.binding.info().transforms.unity {
        return Err(Error::Gpu(
            "recipe differs from resident camera basis".into(),
        ));
    }
    if source.geometry().is_none()
        && (recipe
            .grain
            .parameters(recipe.composition.crop().size)?
            .is_some()
            || recipe
                .halation
                .parameters(recipe.composition.crop().size)?
                .is_some())
    {
        return Err(Error::Gpu(
            "photographic processing requires declared raster geometry".into(),
        ));
    }
    Ok(resident::raster(source, layout))
}

#[cfg(all(feature = "render", feature = "raw", feature = "project"))]
pub(crate) fn reconstruct_neutral(neutral: Value, working: FrameRaster) -> Result<Value, Error> {
    reconstruct_positive(neutral, working, None)
}

#[cfg(all(feature = "render", feature = "raw", feature = "project"))]
fn reconstruct_for_denoise(repaired: Value, frame: FrameRaster) -> Result<Value, Error> {
    use crate::{evaluation::CellRegion, geometry::SourcePoint};

    let pitch = frame.cell_pitch();
    let source = repaired.domain().finite()?;
    let [left, right] = [source.x, source.right()].map(f64::from);
    let [top, bottom] = [source.y, source.bottom()].map(f64::from);
    let points = [[left, top], [right, top], [left, bottom], [right, bottom]]
        .map(|point| frame.composition.source_to_frame(SourcePoint(point)).0);
    let cells =
        points.map(|p| std::array::from_fn::<_, 2, _>(|i| (p[i] - frame.min.0[i]) / pitch[i]));
    // Effects read the same source extent regardless of how much halo they need.
    // An integer-cell pan translates this extent and its window lattice together.
    let snap_roundoff = |v: f64, axis: usize| {
        let nearest = v.round();
        let tolerance = (1e-9 / pitch[axis]).min(1e-5);
        if (v - nearest).abs() <= tolerance {
            nearest
        } else {
            v
        }
    };
    let low: [f64; 2] = std::array::from_fn(|i| {
        let edge = cells.iter().map(|p| p[i]).fold(0., f64::min);
        snap_roundoff(edge, i).floor()
    });
    let high: [f64; 2] = std::array::from_fn(|i| {
        let edge = cells
            .iter()
            .map(|p| p[i])
            .fold(f64::from(frame.output[i]), f64::max);
        snap_roundoff(edge, i).ceil()
    });
    if (0..2).any(|i| low[i] < f64::from(i32::MIN) || high[i] > f64::from(i32::MAX)) {
        return Err(Error::InvalidParameter(
            "denoise view exceeds source projection limits",
        ));
    }
    let bounds = CellRegion::new(
        low.map(|v| v as i32),
        std::array::from_fn(|i| (high[i] - low[i]) as u32),
    );
    bounds.validate()?;
    reconstruct_positive(repaired, frame, Some(bounds))
}

#[cfg(all(feature = "render", feature = "raw", feature = "project"))]
fn reconstruct_positive(
    neutral: Value,
    frame: FrameRaster,
    bounds: Option<crate::evaluation::CellRegion>,
) -> Result<Value, Error> {
    let mut grid = Grid::from(frame);
    grid.coverage = 8;
    Ok(crate::reconstruction::reconstruct_tiled(neutral, Domain { bounds, grid })?.for_reuse())
}

pub(super) fn repair_neutral(
    image: Value,
    mapping: Mapping,
    repairs: &[crate::repair::Repair],
    #[cfg(test)] replacements: &[crate::photographic::stages::healing::fixtures::Replacement],
) -> Result<Value, Error> {
    let needed = !repairs.is_empty();
    #[cfg(test)]
    let needed = needed || !replacements.is_empty();
    if !needed {
        return Ok(image);
    }
    let domain = image.domain();
    // Resident original-cell arguments have local indices; masks name absolute source cells.
    let image = if domain.grid != Grid::axis_aligned([0.; 2], [1.; 2]) {
        let Mapping::Resident(Some(geometry)) = mapping else {
            return Err(Error::InvalidParameter(
                "healing requires original neutral cells",
            ));
        };
        let region = geometry.region();
        if geometry.is_pair()
            || geometry.size() != [region.width, region.height]
            || domain.grid.axes != [[1., 0.], [0., 1.]]
            || domain.grid.origin != [f64::from(region.x), f64::from(region.y)]
        {
            return Err(Error::InvalidParameter(
                "healing requires original neutral cells",
            ));
        }
        crate::reconstruction::reconstruct(
            image,
            Domain {
                bounds: Some(crate::geometry::cell_region(region)?),
                grid: Grid::axis_aligned([0.; 2], [1.; 2]),
            },
        )?
    } else {
        image
    };
    let image = if repairs.is_empty() {
        image
    } else {
        healing::compose(image, repairs)?
    };
    #[cfg(test)]
    let image = if replacements.is_empty() {
        image
    } else {
        healing::compose_images(image, replacements.to_vec())?
    };
    if image.domain() == domain {
        Ok(image)
    } else {
        crate::reconstruction::reconstruct(image, domain)
    }
}

#[cfg(feature = "project")]
pub(super) fn film_parameters(
    recipe: &ImageRecipe,
) -> Result<(Option<GrainResponse>, Option<HalationParameters>), Error> {
    let crop = recipe.composition.crop().size;
    Ok((
        recipe.grain.parameters(crop)?,
        recipe.halation.parameters(crop)?,
    ))
}

pub(super) fn film_effects(
    mut image: Value,
    grain: Option<GrainResponse>,
    halation: Option<HalationParameters>,
    seed: u64,
    output: Option<PresentationMapping>,
) -> Result<Value, Error> {
    if let Some(film) = grain {
        image = ImageMtfParameters {
            sigma: film.image_mtf_sigma,
        }
        .compose(image)?;
    }
    if let Some(halation) = halation {
        image = halation.compose(image)?;
    }
    if let Some(output) = output {
        image = output.compose(image)?;
    }
    if let Some(film) = grain.filter(|film| film.amplitude > 0.) {
        image = film.grain().compose(image, seed);
    }
    #[cfg(test)]
    let image = super::authoring::suffix(image)?;
    Ok(image)
}

#[cfg(all(feature = "render", feature = "raw", feature = "project"))]
fn view_grading(
    limits: &wgpu::Limits,
    recipe: &ImageRecipe,
    frame: FrameRaster,
    coverage: u32,
) -> Result<(Grading, Option<PresentationMapping>), Error> {
    let grading = recipe_grading(limits, recipe, Mapping::Originals)?.for_grid(coverage);
    grading.require_extent(frame.composition.area())?;
    Ok((
        grading,
        Some(PresentationMapping::new(frame, frame, coverage)),
    ))
}

pub(super) fn inspection(
    source: Value,
    field: Option<Arc<GpuFlatField>>,
    mapping: Mapping,
    matrix: glam::DMat3,
    continuous: bool,
    view: crate::photographic::stages::interpretation::InspectionView,
) -> Result<Value, Error> {
    crate::source::validate_camera_matrix(matrix)?;
    validate_camera_range(matrix, field.as_deref(), continuous)?;
    view.inspect(camera_image(source, field, mapping)?, matrix)
}

/// Build an original-grid working-positive calculation from linear camera light at nominal white 1.
pub fn original_image(
    source: Value,
    field: Option<Arc<GpuFlatField>>,
    program: crate::photographic::stages::interpretation::InputTransform,
    grading: Grading,
    repairs: &[crate::repair::Repair],
) -> Result<Value, Error> {
    require_original_grid(&source, &grading)?;
    program.validate_range(field.as_deref(), true)?;
    let camera = camera_image(source, field, Mapping::Originals)?;
    graded_source(camera, program, Mapping::Originals, &grading, repairs)
}
pub(super) fn require_original_grid(source: &Value, grading: &Grading) -> Result<(), Error> {
    if source.domain().grid != Grid::axis_aligned([0.; 2], [1.; 2]) {
        return Err(Error::InvalidParameter(
            "photographic conversion requires original camera cells",
        ));
    }
    grading.require_extent(crate::geometry::source_region(source.domain().finite()?)?)
}

pub(super) fn graded_source(
    camera: Value,
    program: InputTransform,
    mapping: Mapping,
    grading: &Grading,
    repairs: &[crate::repair::Repair],
) -> Result<Value, Error> {
    let unrepaired = program.positive(camera)?;
    let neutral = repair_neutral(
        unrepaired,
        mapping,
        repairs,
        #[cfg(test)]
        &[],
    )?;
    film_effects(grading.compose(neutral)?, None, None, 0, None)
}

pub(crate) fn inspection_original(
    source: Value,
    field: Option<Arc<GpuFlatField>>,
    matrix: glam::DMat3,
    view: crate::photographic::stages::interpretation::InspectionView,
) -> Result<Value, Error> {
    if source.domain().grid != Grid::axis_aligned([0.; 2], [1.; 2]) {
        return Err(Error::InvalidParameter(
            "inspection requires original camera cells",
        ));
    }
    inspection(source, field, Mapping::Originals, matrix, true, view)
}

#[cfg(all(feature = "render", feature = "raw", feature = "project"))]
pub(crate) fn inspection_view(
    neutral: Value,
    parameters: ProcessingParameters,
    presentation: crate::frame_raster::FrameRaster,
) -> Result<Value, Error> {
    let output = view_domain(presentation, neutral.domain().grid.coverage);
    window(
        crate::photographic::stages::interpretation::inspect_filtered(
            neutral.for_reuse(),
            parameters,
        )?,
        output.finite()?,
    )
    .map_err(Into::into)
}

#[cfg(all(feature = "render", feature = "project"))]
#[derive(Clone, Copy)]
pub(crate) enum Fidelity {
    AllowOmissions,
    #[cfg(any(test, feature = "export"))]
    RequireAll,
}

/// A setting that cannot be applied, but can be omitted from a preview.
#[cfg(all(feature = "render", feature = "project"))]
#[derive(Debug)]
pub enum DisplayIssue {
    Reproduction(Error),
}

#[cfg(all(feature = "render", feature = "project"))]
impl DisplayIssue {
    pub fn summary(&self) -> &'static str {
        match self {
            Self::Reproduction(_) => "Reproduction unavailable",
        }
    }

    pub fn cause(&self) -> &Error {
        match self {
            Self::Reproduction(error) => error,
        }
    }
}

/// Catalogue failures are intrinsic to the settings. Preparation failures are
/// stable for the device and selection, so a captured frame can report its own
/// omission without repeating preparation or consulting the latest edits.
#[cfg(all(feature = "render", feature = "project"))]
pub(crate) fn display_issue(
    treatments: &crate::colour_treatments::Treatments,
    looks: Option<&crate::photographic::stages::look::Looks>,
) -> Option<DisplayIssue> {
    let record = treatments.reproduction.as_ref()?;
    let error = match record.resolve() {
        Err(error) => error,
        Ok(selection) => looks?.cached_reproduction(selection)?.err()?,
    };
    Some(DisplayIssue::Reproduction(error))
}

/// Assemble the display suffix only for calculations that actually use it.
#[cfg(all(feature = "render", feature = "project"))]
pub(crate) async fn display(
    mut image: Value,
    treatments: &crate::colour_treatments::Treatments,
    looks: &crate::photographic::stages::look::Looks,
    target: &crate::photographic::stages::display_rendering::Target,
    fidelity: Fidelity,
) -> Result<Value, Error> {
    use crate::photographic::stages::look::Looks;
    if let Some(asset) = &treatments.lut {
        image = Looks::apply_lut(image, looks.resource(asset.lut())?);
    }
    if let Some(record) = &treatments.reproduction {
        let result = match record.resolve() {
            Ok(selection) => looks.reproduction(selection).await,
            Err(error) => Err(error),
        };
        match result {
            Ok(lut) => image = Looks::apply_lut(image, lut),
            Err(Error::Cancelled) => return Err(Error::Cancelled),
            Err(_) if matches!(fidelity, Fidelity::AllowOmissions) => {}
            Err(error) => return Err(error),
        }
    }
    target.apply(image)
}

#[cfg(feature = "render")]
pub fn display_output(
    image: Value,
    luts: &crate::colour_treatments::LutChain,
    looks: &crate::photographic::stages::look::Looks,
    drt: &crate::photographic::stages::display_rendering::Target,
) -> Result<Value, Error> {
    drt.apply(looks.apply(image, luts)?)
}
