//! Export native training measurements or ranked suggestions in original source coordinates.
use antitone::{
    raw::{RawFile, demosaic::Bayer},
    scan::DevelopedSource,
};
use antitone_dust_detection::{candidates, rank};
use serde_json::json;
use std::{
    env,
    io::{self, BufWriter},
    path::Path,
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let [mode, raw, crop] = args.as_slice() else {
        return Err("usage: dust-measure features|rank RAW CORNERS_JSON".into());
    };
    let corners: [[f64; 2]; 4] = serde_json::from_slice(std::fs::read(crop)?.as_slice())?;
    let wb = Some([1.; 4]);
    let mut raw = RawFile::open_with_wb(Path::new(raw), wb)?;
    raw.set_bayer(Bayer::Standalone);
    let src = DevelopedSource::from_raw(raw, wb)?;
    let a = src.area();
    let rows = candidates(
        [a.width, a.height],
        corners.map(|[x, y]| [x - f64::from(a.x), y - f64::from(a.y)]),
        |p, row| src.read_transmission_row(p, row).map_err(|e| e.to_string()),
        || false,
    )?;
    let absolute = |[x, y]: [u32; 2]| [x + a.x, y + a.y];
    let output: Vec<_> = match mode.to_str() {
        Some("features") => rows
            .iter()
            .map(|r| json!({"point":absolute(r.point),"features":r.features()}))
            .collect(),
        Some("rank") => rank(&rows, f64::NEG_INFINITY)
            .iter()
            .map(|r| json!({"point":absolute(r.point),"score":r.score}))
            .collect(),
        _ => return Err("expected features or rank".into()),
    };
    serde_json::to_writer(BufWriter::new(io::stdout().lock()), &output)?;
    Ok(())
}
