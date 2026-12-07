use super::*;

pub(super) struct Pixels {
    width: usize,
    height: usize,
    rgb: Vec<[u8; 3]>,
}
pub(super) struct Views {
    pub(super) origin: [u32; 2],
    pub(super) detail: Pixels,
    pub(super) context: Pixels,
}
impl Views {
    pub(super) fn prepare(
        source: &crate::scan::DevelopedSource,
        crop: [[f64; 2]; 4],
        cancel: &Cancellation,
    ) -> Result<Self, String> {
        let area = source.area();
        let bounds = |axis: usize, limit: u32| {
            let v = crop.map(|p| p[axis]);
            [
                v.into_iter()
                    .fold(f64::INFINITY, f64::min)
                    .floor()
                    .clamp(0., limit.into()) as u32,
                v.into_iter()
                    .fold(f64::NEG_INFINITY, f64::max)
                    .ceil()
                    .clamp(0., limit.into()) as u32,
            ]
        };
        let [x, end_x] = bounds(0, area.width);
        let [y, end_y] = bounds(1, area.height);
        let w = end_x - x;
        let h = end_y - y;
        if w == 0 || h == 0 {
            return Err("Empty strand search window".into());
        }
        let camera = source.camera_image().map_err(|e| e.to_string())?;
        let log_rgb = |u, v| {
            camera
                .pixel(area.x + x + u, area.y + y + v)
                .map(|p| p.to_array().map(|c| c.max(1e-8).ln()))
                .map_err(|e| e.to_string())
        };
        let mut samples: [Vec<f64>; 3] = Default::default();
        for v in (0..h).step_by(37) {
            if cancel.is_cancelled() {
                return Err("Cancelled".into());
            }
            for u in (0..w).step_by(37) {
                for (s, c) in samples.iter_mut().zip(log_rgb(u, v)?) {
                    s.push(c)
                }
            }
        }
        let limits = samples.map(|mut s| {
            s.sort_unstable_by(f64::total_cmp);
            let lo = s[s.len() / 200];
            (lo, (s[s.len() * 199 / 200] - lo).max(0.1))
        });
        let (w, h) = (w as usize, h as usize);
        let mut rgb = Vec::with_capacity(w * h);
        for v in 0..h {
            check(cancel)?;
            for u in 0..w {
                let sample = log_rgb(u as u32, v as u32)?;
                rgb.push(std::array::from_fn(|k| {
                    let (lo, span) = limits[k];
                    255 - (((sample[k] - lo) / span).clamp(0., 1.) * 255.).round() as u8
                }));
            }
        }
        // Quarter-size context uses the same rounded, inverted RGB samples as the detail view.
        let cw = (w / 4).max(1);
        let ch = (h / 4).max(1);
        let mut small = Vec::with_capacity(cw * ch);
        for v in 0..ch {
            check(cancel)?;
            for u in 0..cw {
                let mut sum = [0u32; 3];
                for dy in 0..4 {
                    for dx in 0..4 {
                        let pixel = rgb[(v * 4 + dy).min(h - 1) * w + (u * 4 + dx).min(w - 1)];
                        for c in 0..3 {
                            sum[c] += u32::from(pixel[c]);
                        }
                    }
                }
                small.push(sum.map(|v| ((v + 7) / 16) as u8));
            }
        }
        Ok(Self {
            origin: [x, y],
            detail: Pixels {
                width: w,
                height: h,
                rgb,
            },
            context: Pixels {
                width: cw,
                height: ch,
                rgb: small,
            },
        })
    }
}
impl Pixels {
    fn at(&self, x: i64, y: i64) -> [u8; 3] {
        self.rgb[y.clamp(0, self.height as i64 - 1) as usize * self.width
            + x.clamp(0, self.width as i64 - 1) as usize]
    }
    pub(super) fn local(&self, [x, y]: [u32; 2], out: &mut Vec<u8>) {
        let off = out.len();
        out.resize(off + 3 * 96 * 96, 0);
        for j in 0..96 {
            for i in 0..96 {
                let rgb = self.at(i64::from(x) + i as i64 - 48, i64::from(y) + j as i64 - 48);
                for k in 0..3 {
                    out[off + k * 96 * 96 + j * 96 + i] = rgb[2 - k];
                }
            }
        }
    }
    pub(super) fn view(&self, [x, y]: [u32; 2], out: &mut Vec<f32>) {
        // The encoder was fit on uint8 bilinear resizes: interpolate and round before normalization.
        const SIDE: usize = 210;
        let axis = std::array::from_fn::<_, SIDE, _>(|i| {
            let p = ((i as f64 + 0.5) * (160. / 210.) - 0.5) as f32;
            let lo = p.floor();
            let a = ((p - lo) * 2048.).round_ties_even() as i32;
            ((lo as i64).clamp(0, 159), (lo as i64 + 1).clamp(0, 159), a)
        });
        let off = out.len();
        out.resize(off + 3 * SIDE * SIDE, 0.);
        let x = i64::from(x) - 80;
        let y = i64::from(y) - 80;
        for (j, &(y0, y1, b)) in axis.iter().enumerate() {
            for (i, &(x0, x1, a)) in axis.iter().enumerate() {
                let [p, q, r, s] = [
                    self.at(x + x0, y + y0),
                    self.at(x + x1, y + y0),
                    self.at(x + x0, y + y1),
                    self.at(x + x1, y + y1),
                ];
                for k in 0..3 {
                    let top = (i32::from(p[k]) * (2048 - a) + i32::from(q[k]) * a) >> 4;
                    let bottom = (i32::from(r[k]) * (2048 - a) + i32::from(s[k]) * a) >> 4;
                    let value = (((top * (2048 - b)) >> 16) + ((bottom * b) >> 16) + 2) >> 2;
                    out[off + k * SIDE * SIDE + j * SIDE + i] =
                        (value as f32 / 255. - [0.485, 0.456, 0.406][k]) / [0.229, 0.224, 0.225][k];
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edge_crops_keep_the_local_bgr_and_resized_rgb_layouts() {
        let pixels = Pixels {
            width: 2,
            height: 2,
            rgb: vec![[0, 19, 3], [250, 67, 13], [51, 78, 204], [222, 199, 254]],
        };
        let mut local = Vec::new();
        pixels.local([0, 0], &mut local);
        assert_eq!([local[0], local[96 * 96], local[2 * 96 * 96]], [3, 19, 0]);
        assert_eq!(local[49 * 96 + 49], 254);
        let mut view = Vec::new();
        pixels.view([0, 0], &mut view);
        for (x, y, want) in [
            (0, 0, [0, 19, 3]),
            (106, 105, [161, 50, 9]),
            (106, 106, [161, 118, 155]),
            (209, 209, [222, 199, 254]),
        ] {
            for k in 0..3 {
                assert_eq!(
                    view[k * 210 * 210 + y * 210 + x],
                    (f32::from(want[k] as u8) / 255. - [0.485, 0.456, 0.406][k])
                        / [0.229, 0.224, 0.225][k]
                );
            }
        }
    }
}
