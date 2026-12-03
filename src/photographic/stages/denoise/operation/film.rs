use super::{
    BANDS, Calculation, CellRegion, Denoise, DenoiseSettings, Domain, Error, FINE_BANDS, Stride,
};
use crate::evaluation::value::{Access, Operation};

/// Subtract a guided colour residual from the twice-smoothed positive. Spline
/// levels approximate a wide Gaussian with a fixed number of taps per octave.
pub(super) struct FilmChroma {
    end: usize,
    blend: f32,
    strength: f32,
    gradient_scale: [f32; 2],
}

impl FilmChroma {
    pub(super) fn new(
        settings: DenoiseSettings,
        strides: [Stride; BANDS],
        pitch: [f64; 2],
    ) -> Option<Self> {
        let octave = settings.scale.log2();
        if settings.chroma == 0. || octave <= 1. {
            return None;
        }
        let upper = octave.ceil();
        let end = upper as usize + 1;
        if strides[end - 1] == [0; 2] {
            return None;
        }
        Some(Self {
            end,
            blend: (octave - (upper - 1.)) as f32,
            strength: 0.83 * settings.chroma as f32,
            gradient_scale: pitch.map(|p| (1.15 * settings.scale / p) as f32),
        })
    }

    pub(super) fn end(&self) -> usize {
        self.end
    }

    pub(super) fn key(&self) -> (usize, [u32; 4]) {
        (self.end, self.arguments().map(f32::to_bits))
    }

    fn arguments(&self) -> [f32; 4] {
        let [dx, dy] = self.gradient_scale;
        [self.blend, self.strength, dx, dy]
    }

    pub(super) fn needs_neighbors(&self, level: usize) -> bool {
        (self.end - 1..=self.end).contains(&level)
    }

    pub(super) fn apply(
        &self,
        denoise: &Denoise,
        domain: Domain,
        regions: [CellRegion; BANDS + 1],
        smoothed: Calculation,
        output: CellRegion,
        base: Calculation,
    ) -> Result<Calculation, Error> {
        let colour = Calculation::new(
            domain,
            regions[FINE_BANDS],
            vec![smoothed],
            Operation::new(
                "Denoise Lab colour v1",
                (),
                include_str!("film_colour.wgsl"),
                "lab_colour",
                Access::Pointwise,
            ),
        )?;
        let mut upper = colour.clone();
        let mut lower = upper.clone();
        for band in FINE_BANDS..self.end {
            lower = upper;
            upper = denoise.blur_level(
                domain,
                regions[band + 1],
                denoise.strides[band],
                lower.clone(),
            )?;
        }
        if self.blend == 1. {
            lower = upper.clone();
        }

        let bounds = denoise.bounds;
        let uniform = [
            [bounds.x, bounds.y, bounds.right(), bounds.bottom()].map(|v| v as u32),
            self.arguments().map(f32::to_bits),
        ];
        Calculation::new(
            domain,
            output,
            vec![base, colour, lower, upper],
            Operation::new(
                "Denoise film chroma v1",
                uniform,
                include_str!("film_chroma.wgsl"),
                "pixel",
                Access::Neighborhood,
            )
            .with_uniform("Parameters", &uniform)
            .with_input_access(vec![
                Access::Pointwise,
                Access::Pointwise,
                Access::Neighborhood,
                Access::Neighborhood,
            ])
            .with_sampling_work(12),
        )
        .map_err(Into::into)
    }
}
