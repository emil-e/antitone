//! Photographic stage order, reusable prefixes and quality variants.
//!
//! Named endpoints place reconstruction and select repairs and film effects for each sampling path.
//! `film_effects` orders the shared post-grade stages.
//! Inspection branches before inversion; request routing and operation mathematics have separate owners.

use super::*;
use crate::photographic::stages::healing::operation as healing;
use crate::photographic::stages::interpretation::InputTransform;
use crate::photographic::stages::interpretation::operation::{Native, Working};
use crate::photographic::stages::{
    grain::GrainResponse, halation::HalationParameters, image_mtf::ImageMtfParameters,
};
#[cfg(all(feature = "render", feature = "raw", feature = "project"))]
use crate::{frame_raster::FrameRaster, image_recipe::quality::PreviewQuality};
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
pub(crate) fn original_unrepaired(
    codes: Value,
    field: Option<Arc<GpuFlatField>>,
    recipe: &ImageRecipe,
) -> Result<Value, Error> {
    let matrix = original_basis(&codes, recipe)?;
    recipe_unrepaired(codes, field, recipe, matrix, Mapping::Originals, true)
}

#[cfg(feature = "project")]
fn original_basis(codes: &Value, recipe: &ImageRecipe) -> Result<glam::DMat3, Error> {
    if codes.domain().grid != Grid::axis_aligned([0.; 2], [1.; 2])
        || crate::geometry::source_region(codes.domain().finite()?)?
            != recipe
                .neutral
                .binding
                .development()
                .layout
                .active_area
                .into()
    {
        return Err(Error::InvalidParameter(
            "recipe requires its original camera cells",
        ));
    }
    recipe_basis(recipe)
}

#[cfg(feature = "project")]
fn recipe_basis(recipe: &ImageRecipe) -> Result<glam::DMat3, Error> {
    Ok(glam::DMat3::from_cols_array_2d(
        &recipe.neutral.binding.development().camera_to_ap1,
    ))
}

#[cfg(all(test, feature = "project"))]
pub(crate) fn original_camera(
    codes: Value,
    field: Option<Arc<GpuFlatField>>,
    recipe: &ImageRecipe,
) -> Result<Value, Error> {
    let matrix = original_basis(&codes, recipe)?;
    recipe_camera(codes, field, recipe, matrix, Mapping::Originals, true)
}

#[cfg(feature = "project")]
fn recipe_camera(
    codes: Value,
    field: Option<Arc<GpuFlatField>>,
    recipe: &ImageRecipe,
    matrix: glam::DMat3,
    mapping: Mapping,
    continuous: bool,
) -> Result<Value, Error> {
    require_field(field.as_ref(), recipe)?;
    validate_camera_range(matrix, field.as_deref(), continuous)?;
    Ok(camera_image(codes, field, mapping))
}

#[cfg(feature = "project")]
fn recipe_unrepaired(
    codes: Value,
    field: Option<Arc<GpuFlatField>>,
    recipe: &ImageRecipe,
    matrix: glam::DMat3,
    mapping: Mapping,
    continuous: bool,
) -> Result<Value, Error> {
    let program = InputTransform::from_recipe(&recipe.neutral)?;
    validate_camera_range(program.matrix(), field.as_deref(), continuous)?;
    let camera = recipe_camera(codes, field, recipe, matrix, mapping, continuous)?;
    let matrix = program.matrix();
    interpret_camera(camera, Interpretation::Program(program), matrix)
}

#[cfg(feature = "project")]
pub(super) fn require_field(
    field: Option<&Arc<GpuFlatField>>,
    recipe: &ImageRecipe,
) -> Result<(), Error> {
    if recipe.neutral.correction.as_ref() != field.map(|field| field.field()) {
        return Err(Error::Gpu(
            "recipe and GPU flat-field resources differ".into(),
        ));
    }
    Ok(())
}

#[cfg(feature = "project")]
pub(crate) fn original_neutral(
    codes: Value,
    field: Option<Arc<GpuFlatField>>,
    recipe: &ImageRecipe,
) -> Result<Value, Error> {
    let unrepaired = original_unrepaired(codes, field, recipe)?;
    healing::compose(unrepaired, &recipe.repairs)
}

/// Measurement endpoints use unrepaired original cells and stop before film effects.
#[cfg(all(
    feature = "gpu",
    feature = "raw",
    feature = "project",
    feature = "render"
))]
pub fn measured_baseline(
    codes: Value,
    field: Option<Arc<GpuFlatField>>,
    recipe: &ImageRecipe,
) -> Result<Value, Error> {
    Grading::baseline_image(original_unrepaired(codes, field, recipe)?, recipe.baseline)
}

#[cfg(all(
    feature = "gpu",
    feature = "raw",
    feature = "project",
    feature = "render"
))]
pub fn measured_grade(
    limits: &wgpu::Limits,
    codes: Value,
    field: Option<Arc<GpuFlatField>>,
    recipe: &ImageRecipe,
) -> Result<Value, Error> {
    let roll = measured_baseline(codes, field, recipe)?;
    recipe_grading(limits, recipe, Mapping::Originals)?.layers(roll)
}

#[cfg(all(feature = "render", feature = "raw", feature = "project"))]
fn native_arguments(
    corrections: &crate::photographic::stages::flat_field::resources::Cache,
    developed: &Arc<crate::scan::DevelopedSource>,
    recipe: &ImageRecipe,
) -> Result<(Value, Option<Arc<GpuFlatField>>), Error> {
    recipe.neutral.require_source(developed)?;
    if recipe.composition.area() != developed.area() {
        return Err(Error::InvalidParameter(
            "composition belongs to a different source grid",
        ));
    }

    let source = crate::photographic::camera::camera_source(developed)?;
    let field = corrections.gpu(recipe.neutral.correction.as_ref())?;
    Ok((source, field))
}

#[cfg(all(feature = "render", feature = "raw", feature = "project"))]
pub(crate) fn native_originals(
    device: &wgpu::Device,
    corrections: &crate::photographic::stages::flat_field::resources::Cache,
    developed: &Arc<crate::scan::DevelopedSource>,
    recipe: &ImageRecipe,
) -> Result<Value, Error> {
    let (source, field) = native_arguments(corrections, developed, recipe)?;
    processed_originals(&device.limits(), source, field, recipe)
}

#[cfg(feature = "project")]
pub(crate) fn processed_originals(
    limits: &wgpu::Limits,
    codes: Value,
    field: Option<Arc<GpuFlatField>>,
    recipe: &ImageRecipe,
) -> Result<Value, Error> {
    let repaired = original_neutral(codes, field, recipe)?;
    let positive = denoise_positive(repaired, recipe)?;
    finish_on_input_grid(limits, positive, recipe, Mapping::Originals)
}

#[cfg(feature = "project")]
fn denoise_positive(repaired: Value, recipe: &ImageRecipe) -> Result<Value, Error> {
    if let Some(settings) = recipe.noise_reduction() {
        denoise::apply(repaired, settings)
    } else {
        Ok(repaired)
    }
}

#[cfg(feature = "project")]
fn finish_on_input_grid(
    limits: &wgpu::Limits,
    neutral: Value,
    recipe: &ImageRecipe,
    mapping: Mapping,
) -> Result<Value, Error> {
    let graded = recipe_grading(limits, recipe, mapping)?.compose(neutral)?;
    film_on_input_grid(graded, recipe)
}

#[cfg(feature = "project")]
pub(super) fn film_on_input_grid(graded: Value, recipe: &ImageRecipe) -> Result<Value, Error> {
    let (grain, halation) = film_parameters(recipe)?;
    film_effects(graded, grain, halation, recipe.grain_seed, None)
}

#[cfg(all(feature = "render", feature = "raw", feature = "project"))]
pub(super) fn sampled_unrepaired(
    codes: Value,
    source: &ProcessingSource,
    field: Option<Arc<GpuFlatField>>,
    recipe: &ImageRecipe,
) -> Result<Value, Error> {
    let matrix = recipe_basis(recipe)?;
    if source.camera_matrix() != matrix {
        return Err(Error::Gpu(
            "recipe differs from resident camera basis".into(),
        ));
    }
    recipe_unrepaired(
        codes,
        field,
        recipe,
        matrix,
        Mapping::Resident(source.geometry()),
        source.continuous,
    )
}

#[cfg(all(feature = "render", feature = "raw", feature = "project"))]
pub(super) fn processed_resident(
    limits: &wgpu::Limits,
    source: &ProcessingSource,
    layout: [u32; 2],
    field: Option<Arc<GpuFlatField>>,
    recipe: &ImageRecipe,
) -> Result<Value, Error> {
    let raster = sampled_raster(source, recipe, layout)?;
    let codes = resident::codes(source, raster)?;
    // Original-coordinate repairs belong to the original-grid route.
    let unrepaired = sampled_unrepaired(codes, source, field, recipe)?;
    finish_on_input_grid(
        limits,
        unrepaired,
        recipe,
        Mapping::Resident(source.geometry()),
    )
}

#[cfg(feature = "project")]
pub(super) fn recipe_grading(
    limits: &wgpu::Limits,
    recipe: &ImageRecipe,
    mapping: Mapping,
) -> Result<Grading, Error> {
    let area = recipe
        .neutral
        .binding
        .development()
        .layout
        .active_area
        .into();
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

#[cfg(all(feature = "render", feature = "raw", feature = "project"))]
fn physical_view(
    limits: &wgpu::Limits,
    codes: Value,
    field: Option<Arc<GpuFlatField>>,
    recipe: &ImageRecipe,
    (frame, quality): (FrameRaster, PreviewQuality),
) -> Result<Value, Error> {
    let matrix = original_basis(&codes, recipe)?;
    let unrepaired = recipe_unrepaired(codes, field, recipe, matrix, Mapping::Originals, true)?;
    let repaired = healing::compose(unrepaired, &recipe.repairs)?;
    let neutral = if let (PreviewQuality::Detail, Some(settings)) =
        (quality, recipe.noise_reduction())
        && settings.enabled()
    {
        let [x, y] = frame.cell_pitch();
        if x * y < 1. {
            // Enlarging first turns grain into correlated blocks and changes
            // the spectrum used to estimate noise. Use the export lattice.
            reconstruct_neutral(denoise::apply(repaired, settings)?, frame)?
        } else {
            let reconstructed = reconstruct_for_denoise(repaired, frame)?;
            denoise::apply(reconstructed, settings)?
        }
    } else {
        reconstruct_neutral(repaired, frame)?
    };
    grade_display_grid(limits, neutral, recipe, frame)
}

#[cfg(all(feature = "render", feature = "raw", feature = "project"))]
pub(crate) fn preview(
    limits: &wgpu::Limits,
    corrections: &crate::photographic::stages::flat_field::resources::Cache,
    developed: &Arc<crate::scan::DevelopedSource>,
    recipe: &ImageRecipe,
    request: (FrameRaster, PreviewQuality),
) -> Result<Value, Error> {
    let (source, field) = native_arguments(corrections, developed, recipe)?;
    if request.0.composition.area() != crate::geometry::source_region(source.domain().finite()?)? {
        return Err(Error::InvalidParameter(
            "frame belongs to a different source grid",
        ));
    }
    physical_view(limits, source, field, recipe, request)
}

#[cfg(all(feature = "render", feature = "raw", feature = "project"))]
fn sampled_raster(
    source: &ProcessingSource,
    recipe: &ImageRecipe,
    layout: [u32; 2],
) -> Result<crate::photographic::raster::Raster, Error> {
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

pub(super) fn native_image(camera: Value, interpretation: Interpretation) -> Result<Value, Error> {
    Ok(Value::from_operation(
        camera.domain(),
        Some(camera),
        Native::signed(interpretation)?,
    ))
}

pub(super) fn interpret_camera(
    camera: Value,
    interpretation: Interpretation,
    matrix: glam::DMat3,
) -> Result<Value, Error> {
    let working = Working::new(interpretation.clone(), matrix)?;
    let domain = camera.domain();
    let native =
        Value::from_operation(domain, Some(camera), Native::for_rendering(interpretation)?);
    Ok(Value::from_operation(domain, Some(native), working))
}

pub(super) fn repair_neutral(
    image: Value,
    mapping: Mapping,
    repairs: &[crate::dust_repair::Repair],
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

/// Grade a navigation thumbnail on its supplied camera grid.
#[cfg(all(feature = "render", feature = "raw", feature = "project"))]
pub(crate) fn thumbnail(
    limits: &wgpu::Limits,
    source: &ProcessingSource,
    field: Option<Arc<GpuFlatField>>,
    recipe: &ImageRecipe,
    frame: FrameRaster,
) -> Result<Value, Error> {
    let area = frame.composition.area();
    let raster = crate::photographic::raster::Raster::region(area, frame.output);
    let codes = resident::codes(source, raster)?;
    let neutral = covered_camera_cells(sampled_unrepaired(codes, source, field, recipe)?)?;
    grade_display_grid(limits, neutral, recipe, frame)
}

#[cfg(all(feature = "render", feature = "raw", feature = "project"))]
pub(super) fn grade_display_grid(
    limits: &wgpu::Limits,
    neutral: Value,
    recipe: &ImageRecipe,
    frame: FrameRaster,
) -> Result<Value, Error> {
    let coverage = neutral.domain().grid.coverage;
    let grading = recipe_grading(limits, recipe, Mapping::Originals)?.for_grid(coverage);
    grading.require_extent(frame.composition.area())?;
    let (grain, halation) = film_parameters(recipe)?;
    let output = PresentationMapping::new(frame, frame, coverage);
    film_effects(
        grading.compose(neutral)?,
        grain,
        halation,
        recipe.grain_seed,
        Some(output),
    )
}

#[cfg(all(feature = "render", feature = "raw", feature = "project"))]
pub(super) fn covered_camera_cells(neutral: Value) -> Result<Value, Error> {
    let mut domain = neutral.domain();
    domain.grid.coverage = 8;
    crate::reconstruction::reconstruct(neutral, domain)
}

pub(super) fn inspection(
    source: Value,
    field: Option<Arc<GpuFlatField>>,
    mapping: Mapping,
    matrix: glam::DMat3,
    continuous: bool,
    view: crate::photographic::stages::interpretation::InspectionView,
) -> Result<Value, Error> {
    let interpretation = Interpretation::Packed(view.parameters()?);
    validate_camera_range(matrix, field.as_deref(), continuous)?;
    interpret_camera(camera_image(source, field, mapping), interpretation, matrix)
}

/// Build an original-grid working-positive calculation from explicit stage inputs.
pub fn original_image(
    source: Value,
    field: Option<Arc<GpuFlatField>>,
    program: crate::photographic::stages::interpretation::InputTransform,
    grading: Grading,
    repairs: &[crate::dust_repair::Repair],
) -> Result<Value, Error> {
    require_original_grid(&source, &grading)?;
    validate_camera_range(program.matrix(), field.as_deref(), true)?;
    let camera = camera_image(source, field, Mapping::Originals);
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
    repairs: &[crate::dust_repair::Repair],
) -> Result<Value, Error> {
    let matrix = program.matrix();
    let unrepaired = interpret_camera(camera, Interpretation::Program(program), matrix)?;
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
