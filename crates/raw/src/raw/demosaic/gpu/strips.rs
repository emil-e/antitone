//! A single workspace serves every full-width strip, including the final partial one.

use super::{Frame, TRANSFER_BYTES};

// Full-width strips preserve both checkerboard phases when their origins are even.
// Vertical support in rows: three hot passes (6), direction metric (3), checkerboard
// passes (2), HV refinement (1), diagonal decision and refinement (2), final green-site
// interpolation (1). Round 15 up to a Bayer pair. The four-row border is inside this.
const HALO: usize = 16;
const TARGET_PIXELS: usize = 13_000_000;
pub(super) const STORAGE_BUFFERS: usize = 8;
type Parameters = [u32; 16];

pub(super) struct Plan {
    pub layout: Layout,
    output_rows: usize,
}

impl Plan {
    pub fn new(
        width: u32,
        height: u32,
        length: usize,
        pattern: [u8; 4],
        limits: &wgpu::Limits,
        allowance: u64,
    ) -> Result<Self, String> {
        if !matches!(
            pattern,
            [0, 1, 1, 2] | [2, 1, 1, 0] | [1, 0, 2, 1] | [1, 2, 0, 1]
        ) {
            return Err("demosaic requires three-colour Bayer samples".into());
        }
        let (width, height) = (width as usize, height as usize);
        if width == 0 || height == 0 || width.checked_mul(height) != Some(length) {
            return Err("invalid demosaic dimensions".into());
        }
        if limits.max_storage_buffers_per_shader_stage < STORAGE_BUFFERS as u32 {
            return Err("demosaic needs eight storage bindings".into());
        }

        // Balance the interiors rather than paying a full dispatch for a short tail.
        // Match the frame's height parity so the last input can end exactly on the
        // bottom edge without changing the CFA or the workspace dimensions.
        let fit = |count: usize| {
            let rows = height.div_ceil(count).next_multiple_of(2);
            let input_rows = height.min(rows + 2 * HALO + height % 2);
            let layout = Layout::new(width, input_rows, pattern)?;
            layout.admit(limits, allowance)?;
            Ok::<_, String>(Self {
                layout,
                output_rows: if input_rows == height { height } else { rows },
            })
        };
        let target = length.div_ceil(TARGET_PIXELS);
        if let Ok(plan) = fit(target) {
            return Ok(plan);
        }

        // All resource requirements decrease monotonically with strip height.
        let mut low = target + 1;
        let mut high = height.div_ceil(2);
        while low < high {
            let mid = low + (high - low) / 2;
            if fit(mid).is_ok() {
                high = mid;
            } else {
                low = mid + 1;
            }
        }
        fit(high)
    }

    pub fn reconstruct(
        &self,
        image: &[[u16; 4]],
        mut run: impl FnMut(&[[u16; 4]]) -> Result<Frame, String>,
    ) -> Result<Output, String> {
        let width = self.layout.width;
        let height = image.len() / width;
        if self.output_rows == height {
            return run(image).map(Output::Mapped);
        }

        // Publish the complete image only after the final strip succeeds.
        let mut output = Vec::new();
        output
            .try_reserve_exact(image.len())
            .map_err(|e| e.to_string())?;
        output.resize(image.len(), [0; 4]);
        for (i, rows) in output.chunks_mut(width * self.output_rows).enumerate() {
            let first = i * self.output_rows;
            let top = first.saturating_sub(HALO).min(height - self.layout.height);
            let strip = &image[top * width..(top + self.layout.height) * width];
            run(strip)?.copy_rows((first - top) * width, rows)?;
        }
        Ok(Output::Assembled(output))
    }
}

pub(super) enum Output {
    Mapped(Frame),
    Assembled(Vec<[u16; 4]>),
}

impl Output {
    pub fn publish(self, image: &mut [[u16; 4]]) -> Result<(), String> {
        match self {
            Self::Mapped(frame) => frame.copy_rows(0, image),
            Self::Assembled(output) => {
                image.copy_from_slice(&output);
                Ok(())
            }
        }
    }
}

pub(super) struct Layout {
    width: usize,
    height: usize,
    pattern: [u8; 4],
    pub sizes: [u64; STORAGE_BUFFERS],
    pub image_bytes: u64,
    pub working_bytes: u64,
    pub dispatch: [u32; 2],
}

impl Layout {
    pub fn new(width: usize, height: usize, pattern: [u8; 4]) -> Result<Self, String> {
        let pitch = width as u64 + 8;
        let rows = height as u64 + 8;
        let count = pitch
            .checked_mul(rows)
            .filter(|&n| n <= i32::MAX as u64)
            .ok_or("demosaic padded image exceeds signed indexing")?;
        let length = (width * height) as u64;
        let image_bytes = length * 8;
        // Two consecutive measured sites share a word, including across odd rows.
        let mosaic_bytes = length.div_ceil(2) * 4;
        let sizes = [
            mosaic_bytes,
            count * 4,
            count * 4,
            count * 4,
            pitch.div_ceil(2) * rows * 8,
            count * 4,
            count * 4,
            image_bytes,
        ];
        let working_bytes = sizes.iter().sum::<u64>()
            + image_bytes
            + mosaic_bytes.min(TRANSFER_BYTES)
            + size_of::<Parameters>() as u64;
        Ok(Self {
            width,
            height,
            pattern,
            sizes,
            image_bytes,
            working_bytes,
            dispatch: [pitch.div_ceil(16) as u32, rows.div_ceil(16) as u32],
        })
    }

    pub fn parameters(&self, image: &[[u16; 4]]) -> Parameters {
        let width = self.width as u32;
        let height = self.height as u32;
        let pattern = self
            .pattern
            .iter()
            .enumerate()
            .map(|(i, &c)| u32::from(c) << (2 * i))
            .sum();
        let mut words = [0; 16];
        words[..6].copy_from_slice(&[
            width,
            height,
            width + 8,
            height + 8,
            pattern,
            (width + 8).div_ceil(2),
        ]);
        words[8..].copy_from_slice(&self.ranges(image).map(f32::to_bits));
        words
    }

    // Only the bounds are global. Reduce the measured sites of the original mosaic
    // once, before defect correction. Keep independent accumulators per row phase.
    fn ranges(&self, image: &[[u16; 4]]) -> [f32; 8] {
        let mut low = [u16::MAX; 4];
        let mut high = [0; 4];
        for (y, row) in image.chunks_exact(self.width).enumerate() {
            let [a, b] = self.channels(y);
            let (mut al, mut ah) = (low[a], high[a]);
            let (mut bl, mut bh) = (low[b], high[b]);
            let (pairs, tail) = row.as_chunks::<2>();
            for [p, q] in pairs {
                al = al.min(p[a]);
                ah = ah.max(p[a]);
                bl = bl.min(q[b]);
                bh = bh.max(q[b]);
            }
            if let Some(p) = tail.first() {
                al = al.min(p[a]);
                ah = ah.max(p[a]);
            }
            low[a] = al;
            low[b] = bl;
            high[a] = ah;
            high[b] = bh;
        }
        // DHT initializes the minimum from the first CFA colour only.
        let mut ranges = [0.5; 8];
        let first = self.pattern[0] as usize;
        ranges[first] = f32::from(low[first]).max(0.5);
        for (dst, max) in ranges[4..].iter_mut().zip(high) {
            *dst = f32::from(max).max(0.5);
        }
        ranges
    }

    fn channels(&self, y: usize) -> [usize; 2] {
        let offset = (y % 2) * 2;
        [
            self.pattern[offset] as usize,
            self.pattern[offset + 1] as usize,
        ]
    }

    pub fn pack_mosaic(
        &self,
        image: &[[u16; 4]],
        mut first: usize,
        samples: wgpu::WriteOnly<'_, [[u8; 2]]>,
    ) {
        let width = self.width;
        let count = samples.len().min(image.len() - first);
        let (mut remaining, mut padding) = samples.split_at(count);
        padding.fill([0; 2]);

        // A staging batch may start partway through a row. Keep division and CFA
        // row selection outside the per-pixel loop and write directly into staging.
        while !remaining.is_empty() {
            let x = first % width;
            let y = first / width;
            let n = remaining.len().min(width - x);
            let (row, rest) = remaining.split_at(n);
            let channels = self.channels(y);
            let a = channels[x & 1];
            let b = channels[(x + 1) & 1];
            let (pairs, tail) = image[first..first + n].as_chunks::<2>();
            let (out, last) = row.into_chunks::<2>();
            for (dst, [left, right]) in out.into_iter().zip(pairs) {
                dst.write([left[a].to_le_bytes(), right[b].to_le_bytes()]);
            }
            for (dst, pixel) in last.into_iter().zip(tail) {
                dst.write(pixel[a].to_le_bytes());
            }
            first += n;
            remaining = rest;
        }
    }

    pub fn admit(&self, limits: &wgpu::Limits, working_bytes: u64) -> Result<(), String> {
        if self.working_bytes > working_bytes {
            return Err("demosaic exceeds its working-memory allowance".into());
        }
        if self.sizes.iter().any(|&bytes| {
            bytes > limits.max_buffer_size || bytes > limits.max_storage_buffer_binding_size
        }) || self
            .dispatch
            .iter()
            .any(|&n| n > limits.max_compute_workgroups_per_dimension)
        {
            return Err("demosaic exceeds device buffer or dispatch limits".into());
        }
        Ok(())
    }
}
