//! Read-only direct-SDK diagnostic. No editor/source-store publication.

use std::path::PathBuf;
use std::time::Instant;

use antitone_dng_sdk::{Cancellation, Samples, decode};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args_os().skip(1);
    let usage = "Usage: antitone-dng-probe MAX_SENSOR_PIXELS FILE.DNG ...";
    let max_pixels: u32 = args.next().ok_or(usage)?.to_str().ok_or(usage)?.parse()?;
    let paths: Vec<PathBuf> = args.map(PathBuf::from).collect();
    if max_pixels == 0 || paths.is_empty() {
        return Err(usage.into());
    }
    let cancel = Cancellation::default();
    for path in paths {
        let start = Instant::now();
        let decoded = decode(&path, max_pixels, &cancel)?;
        let seconds = start.elapsed().as_secs_f64();
        let header = decoded.header;
        let (layout, codes) = match &decoded.samples {
            Samples::Mosaic(sites) => ("Bayer", sites.as_ref()),
            Samples::CameraRgb(rgb) => ("LinearRaw", rgb.as_flattened()),
        };

        // Include inactive margins and keep the original interleaving. The digest
        // covers the stored codes, not the file's compression or interpretation.
        let mut digest = blake3::Hasher::new();
        let mut min = u16::MAX;
        let mut max = 0;
        let mut sum = 0_u64;
        for &code in codes {
            min = min.min(code);
            max = max.max(code);
            sum += u64::from(code);
            digest.update(&code.to_le_bytes());
        }
        let mean = sum as f64 / codes.len() as f64;
        println!("SOURCE {}", path.display());
        println!(
            "decode_seconds={seconds:.6} layout={layout} bits={}",
            header.capture.bits_per_sample
        );
        println!(
            "original={:?} active={:?} origin={:?} crop={:?} orientation={}",
            header.original_dimensions,
            header.dimensions,
            header.active_origin,
            header.default_crop,
            header.orientation
        );
        println!("sensor_digest={}", digest.finalize());
        println!("code_min={min} code_max={max} code_mean={mean}");
        println!(
            "opcodes={:?} illuminants={} as_shot={:?}",
            header.opcodes.each_ref().map(Vec::len),
            header.profile.illuminants.len(),
            header.profile.as_shot.map(|shot| shot.white)
        );
        println!(
            "unity_to_xyz_d50_columns={:?}",
            header.profile.unity_to_xyz_d50.to_cols_array_2d()
        );
    }
    Ok(())
}
