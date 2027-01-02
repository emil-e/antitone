//! Photographic stage order, reusable prefixes and quality variants.
//!
//! `photograph` produces the complete scene-linear image. Tools call the
//! specific calculations they need without admitting later stages.
//! Inspection branches before inversion; request routing and operation mathematics have separate owners.

use super::*;
#[cfg(all(feature = "render", feature = "raw", feature = "project"))]
pub(crate) mod preview;
#[cfg(all(feature = "render", feature = "raw", feature = "project"))]
use crate::frame_raster::FrameRaster;
#[cfg(feature = "project")]
use crate::image_recipe::ImageRecipe;
#[cfg(all(feature = "project", feature = "render", any(feature = "raw", test)))]
use crate::photographic::stages::denoise;
use crate::photographic::stages::healing::operation as healing;
use crate::photographic::stages::interpretation::InputTransform;
use crate::photographic::stages::{
    grain::GrainResponse, halation::HalationParameters, image_mtf::ImageMtfParameters,
};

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

#[cfg(all(feature = "project", feature = "render", any(feature = "raw", test)))]
pub(super) fn interpret(
    measurements: Value,
    field: Option<&GpuFlatField>,
    recipe: &ImageRecipe,
    source_gain: f64,
) -> Result<Value, Error> {
    if recipe.composition.area() != recipe.neutral.source.area() {
        return Err(Error::InvalidParameter(
            "composition belongs to a different source grid",
        ));
    }
    let program = InputTransform::from_recipe(&recipe.neutral)?;
    program.validate_source_range(field, source_gain)?;
    program.positive(measurements)
}

#[cfg(all(feature = "render", feature = "project", any(feature = "raw", test)))]
pub(crate) use super::source::Measurements;

/// Where to finish the photograph, independently of the input sampling.
#[cfg(all(feature = "render", feature = "project", any(feature = "raw", test)))]
#[derive(Clone, Copy)]
pub(crate) enum Finish {
    SampleGrid,
    #[cfg(feature = "raw")]
    View(FrameRaster),
}

#[cfg(all(feature = "render", feature = "project", any(feature = "raw", test)))]
pub(crate) async fn photograph(
    limits: &wgpu::Limits,
    measurements: Measurements,
    field: Option<Arc<GpuFlatField>>,
    recipe: &ImageRecipe,
    finish: Finish,
    looks: &crate::photographic::stages::look::Looks,
    fidelity: Fidelity,
) -> Result<Value, Error> {
    let positive = graded(limits, measurements, field, recipe, finish)?;
    let textured = film_texture(positive, recipe, finish)?;
    apply_treatments(textured, &recipe.treatments, looks, fidelity).await
}

#[cfg(all(feature = "render", feature = "project", any(feature = "raw", test)))]
pub(crate) fn graded(
    limits: &wgpu::Limits,
    measurements: Measurements,
    field: Option<Arc<GpuFlatField>>,
    recipe: &ImageRecipe,
    finish: Finish,
) -> Result<Value, Error> {
    #[cfg(feature = "raw")]
    if let Finish::View(frame) = finish
        && frame.composition.area() != recipe.composition.area()
    {
        return Err(Error::InvalidParameter(
            "frame belongs to a different source grid",
        ));
    }
    let (samples, mapping, noise) = match measurements {
        Measurements::Original(light) => {
            let positive = original_positive(light, field, recipe)?;
            let repaired = healing::compose(positive, &recipe.repairs)?;
            (
                repaired,
                Mapping::Originals,
                recipe.noise_reduction().filter(|n| n.enabled()),
            )
        }
        Measurements::Proxy {
            light,
            geometry,
            source_gain,
        } => {
            // Proxies have already averaged original samples. Neither healing
            // nor noise estimation is meaningful on those cells.
            if geometry.is_none() {
                require_nonspatial_effects(recipe)?;
            }
            let positive = interpret(light, field.as_deref(), recipe, source_gain)?;
            (positive, Mapping::Resident(geometry), None)
        }
    };
    let clean = |image| match noise {
        Some(settings) => denoise::apply(image, settings),
        None => Ok(image),
    };
    let grade_samples = |mut grading: Grading, input| {
        if let Mapping::Resident(geometry) = mapping {
            grading.require_geometry(geometry)?;
            grading = grading.with_camera_coordinates(geometry);
        }
        grading.compose(clean(input)?)
    };
    match finish {
        Finish::SampleGrid => grade_samples(recipe_grading(limits, recipe)?, samples),
        #[cfg(feature = "raw")]
        Finish::View(frame) => {
            let grading = view_grading(limits, recipe, frame)?;
            let reconstruct = |image| match mapping {
                Mapping::Originals => reconstruct_neutral(image, frame),
                Mapping::Resident(_) => request::reconstruct_view_input(image, frame),
            };

            // At 1:1 even a flip can change the pyramid's decimation phase.
            // Keep the original or proxy lattice unless the view is reduced.
            let [x, y] = frame.cell_pitch();
            let [sx, sy] = samples.domain().grid.pitch;
            let spatial = grading.has_dynamic_range();
            if spatial && x * y <= sx * sy {
                return reconstruct(grade_samples(grading, samples)?);
            }
            let view = if x * y < sx * sy {
                // Enlarging before denoising would turn grain into correlated blocks.
                reconstruct(clean(samples)?)?
            } else if spatial || noise.is_some() {
                clean(reconstruct_for_spatial(samples, frame)?)?
            } else {
                reconstruct(samples)?
            };
            grading.for_grid(view.domain().grid.coverage).compose(view)
        }
    }
}

#[cfg(all(feature = "render", feature = "project", any(feature = "raw", test)))]
fn film_texture(graded: Value, recipe: &ImageRecipe, finish: Finish) -> Result<Value, Error> {
    let output = match finish {
        Finish::SampleGrid => None,
        #[cfg(feature = "raw")]
        Finish::View(frame) => Some(PresentationMapping::new(
            frame,
            frame,
            graded.domain().grid.coverage,
        )),
    };
    let (grain, halation) = film_parameters(recipe)?;
    film_effects(graded, grain, halation, recipe.grain_seed, output)
}

#[cfg(all(feature = "render", feature = "project"))]
pub(crate) async fn apply_treatments(
    mut image: Value,
    treatments: &crate::colour_treatments::Treatments,
    looks: &crate::photographic::stages::look::Looks,
    fidelity: Fidelity,
) -> Result<Value, Error> {
    use crate::photographic::stages::look::Looks;
    if let Some(asset) = &treatments.lut {
        image = Looks::apply_lut(image, looks.imported(asset.lut()).await?);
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
    Ok(image)
}

#[cfg(all(feature = "render", feature = "project", any(feature = "raw", test)))]
pub(crate) fn original_positive(
    light: Value,
    field: Option<Arc<GpuFlatField>>,
    recipe: &ImageRecipe,
) -> Result<Value, Error> {
    recipe
        .neutral
        .source
        .require_original(&light, field.as_ref())?;
    interpret(
        light,
        field.as_deref(),
        recipe,
        recipe.neutral.source.source_gain(),
    )
}

#[cfg(all(test, feature = "render", feature = "project"))]
pub(crate) fn original_unrepaired(
    light: Value,
    field: Option<Arc<GpuFlatField>>,
    recipe: &ImageRecipe,
) -> Result<Value, Error> {
    let corrected = recipe.neutral.source.developed(light, field.clone())?;
    original_positive(corrected, field, recipe)
}

#[cfg(all(test, feature = "render", feature = "project"))]
pub(crate) fn original_repaired(
    light: Value,
    field: Option<Arc<GpuFlatField>>,
    recipe: &ImageRecipe,
) -> Result<Value, Error> {
    healing::compose(original_unrepaired(light, field, recipe)?, &recipe.repairs)
}

/// Film baseline from corrected original measurements, without adjustment layers.
/// The field bounds the conversion's numeric range; it is not applied here.
#[cfg(all(feature = "render", feature = "project", any(feature = "raw", test)))]
pub fn measured_baseline(
    light: Value,
    field: Option<Arc<GpuFlatField>>,
    recipe: &ImageRecipe,
) -> Result<Value, Error> {
    let positive = original_positive(light, field, recipe)?;
    Grading::baseline_image(positive, recipe.baseline)
}

/// Grade corrected original measurements without repairs, denoising or film effects.
/// The field bounds the conversion's numeric range; it is not applied here.
#[cfg(all(feature = "render", feature = "project", any(feature = "raw", test)))]
pub fn measured_grade(
    limits: &wgpu::Limits,
    light: Value,
    field: Option<Arc<GpuFlatField>>,
    recipe: &ImageRecipe,
) -> Result<Value, Error> {
    let positive = original_positive(light, field, recipe)?;
    recipe_grading(limits, recipe)?.compose(positive)
}

#[cfg(all(feature = "project", feature = "render", any(feature = "raw", test)))]
fn recipe_grading(limits: &wgpu::Limits, recipe: &ImageRecipe) -> Result<Grading, Error> {
    Grading::new(
        limits,
        recipe.baseline,
        recipe.grade.clone(),
        recipe.neutral.source.area(),
    )
}

#[cfg(all(feature = "render", feature = "project", any(feature = "raw", test)))]
fn require_nonspatial_effects(recipe: &ImageRecipe) -> Result<(), Error> {
    if recipe
        .grain
        .parameters(recipe.composition.crop().size)?
        .is_some()
        || recipe
            .halation
            .parameters(recipe.composition.crop().size)?
            .is_some()
    {
        return Err(Error::Gpu(
            "photographic processing requires declared raster geometry".into(),
        ));
    }
    Ok(())
}

#[cfg(all(feature = "render", feature = "raw", feature = "project"))]
pub(crate) fn reconstruct_neutral(neutral: Value, working: FrameRaster) -> Result<Value, Error> {
    reconstruct_positive(neutral, working, None)
}

#[cfg(all(feature = "render", feature = "raw", feature = "project"))]
fn reconstruct_for_spatial(samples: Value, frame: FrameRaster) -> Result<Value, Error> {
    use crate::{evaluation::CellRegion, geometry::SourcePoint};

    let pitch = frame.cell_pitch();
    // Proxy bounds are local cell indices; project the exact source area for both routes.
    let source = crate::geometry::cell_region(frame.composition.area())?;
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
            "view exceeds source projection limits",
        ));
    }
    let bounds = CellRegion::new(
        low.map(|v| v as i32),
        std::array::from_fn(|i| (high[i] - low[i]) as u32),
    );
    bounds.validate()?;
    reconstruct_positive(samples, frame, Some(bounds))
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
) -> Result<Grading, Error> {
    let grading = recipe_grading(limits, recipe)?;
    grading.require_extent(frame.composition.area())?;
    Ok(grading)
}

#[cfg(any(feature = "render", test))]
pub(super) fn inspection(
    source: Value,
    field: Option<Arc<GpuFlatField>>,
    mapping: Mapping,
    matrix: glam::DMat3,
    source_gain: f64,
    view: crate::photographic::stages::interpretation::InspectionView,
) -> Result<Value, Error> {
    let corrected = camera_image(source, field.clone(), mapping)?;
    inspect_light(corrected, field.as_deref(), matrix, source_gain, view)
}

#[cfg(any(feature = "render", test))]
fn inspect_light(
    light: Value,
    field: Option<&GpuFlatField>,
    matrix: glam::DMat3,
    source_gain: f64,
    view: crate::photographic::stages::interpretation::InspectionView,
) -> Result<Value, Error> {
    crate::capture::validate_camera_matrix(matrix)?;
    validate_camera_range(matrix, field, source_gain)?;
    view.inspect(light, matrix)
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

#[cfg(all(test, feature = "project", feature = "render"))]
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
    inspection(
        source,
        field,
        Mapping::Originals,
        matrix,
        crate::capture::MAX_SOURCE_GAIN,
        view,
    )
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
pub enum TreatmentIssue {
    Reproduction(Error),
}

#[cfg(all(feature = "render", feature = "project"))]
impl TreatmentIssue {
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
pub(crate) fn treatment_issue(
    treatments: &crate::colour_treatments::Treatments,
    looks: Option<&crate::photographic::stages::look::Looks>,
) -> Option<TreatmentIssue> {
    let record = treatments.reproduction.as_ref()?;
    let error = match record.resolve() {
        Err(error) => error,
        Ok(selection) => looks?.cached_reproduction(selection)?.err()?,
    };
    Some(TreatmentIssue::Reproduction(error))
}
