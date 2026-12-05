//! Explicit private-roll check that unity WB and the former shared as-shot basis produce the
//! same analyzed positive look. The source project is read-only and supplied through the
//! environment; it is not a repository fixture.

use antitone::{
    color::AP1_TO_XYZ,
    project::{Project, UNITY_WB},
    raw::Rect,
    roll_analysis::{FrameSamples, MAX_SAMPLES_PER_FRAME, estimate},
    scan::DevelopedSource,
};
use glam::DVec3;
use std::path::PathBuf;

fn samples(
    scan: &DevelopedSource,
    area: Rect,
    areas: &antitone::scan_regions::Areas,
) -> (Vec<DVec3>, Vec<DVec3>) {
    let active = scan.area();
    let film = antitone::roll_analysis::scalar::samples(
        scan,
        None,
        area,
        MAX_SAMPLES_PER_FRAME,
        |f| areas.contains_footprint(f, active, false),
        || false,
    )
    .unwrap()
    .unwrap()
    .pixels;
    let picture = antitone::roll_analysis::scalar::samples(
        scan,
        None,
        area,
        MAX_SAMPLES_PER_FRAME,
        |f| areas.contains_footprint(f, active, true),
        || false,
    )
    .unwrap()
    .unwrap()
    .pixels;
    (film, picture)
}

#[test]
#[ignore = "explicit private unity-WB roll; set ANTITONE_UNITY_WB_PROJECT"]
fn unity_wb_roll_analysis_matches_as_shot_look() {
    let project_path = PathBuf::from(
        std::env::var_os("ANTITONE_UNITY_WB_PROJECT").expect("set ANTITONE_UNITY_WB_PROJECT"),
    );
    let project = Project::load(&project_path).unwrap();
    let support_path = std::env::var_os("ANTITONE_UNITY_WB_AREAS").expect(
        "set ANTITONE_UNITY_WB_AREAS to a JSON object mapping source IDs to sampling areas",
    );
    let support: std::collections::HashMap<u64, antitone::scan_regions::Areas> =
        serde_json::from_slice(&std::fs::read(support_path).unwrap()).unwrap();
    assert!(project.input.is_negative());
    let first_path = &project.sources.first().unwrap().path;
    let first_shot = DevelopedSource::open(first_path, None).unwrap();
    let as_shot_wb = first_shot.white_balance();
    assert_ne!(as_shot_wb, UNITY_WB);
    let matrix = first_shot.camera_to_ap1();
    drop(first_shot);

    let mut unity_samples = (Vec::new(), Vec::new());
    let mut as_shot_samples = (Vec::new(), Vec::new());
    for source in &project.sources {
        let areas = support
            .get(&source.id.0)
            .expect("sampling areas for source");
        areas.validate(source.active_area.into()).unwrap();
        let area = Rect::from(source.active_area);
        for (target, wb) in [
            (&mut unity_samples, Some(UNITY_WB)),
            (&mut as_shot_samples, Some(as_shot_wb)),
        ] {
            let scan = DevelopedSource::open(&source.path, wb).unwrap();
            assert_eq!(scan.camera_to_ap1(), matrix);
            let (film, picture) = samples(&scan, area, areas);
            target.0.push(film);
            target.1.push(picture);
        }
    }

    let unity_frames: Vec<_> = (0..project.sources.len())
        .map(|i| FrameSamples {
            camera_to_ap1: matrix,
            film: &unity_samples.0[i],
            picture: &unity_samples.1[i],
        })
        .collect();
    let as_shot_frames: Vec<_> = (0..project.sources.len())
        .map(|i| FrameSamples {
            camera_to_ap1: matrix,
            film: &as_shot_samples.0[i],
            picture: &as_shot_samples.1[i],
        })
        .collect();
    let current = Project::default().input;
    let unity = estimate(&unity_frames, &current, || false)
        .unwrap()
        .unwrap();
    let as_shot = estimate(&as_shot_frames, current, || false)
        .unwrap()
        .unwrap();
    let un = unity.negative;
    let an = as_shot.negative;
    println!(
        "unity: dmin={:?} dmax={:?} gamma_balance={:?} roll_wb={:?} roll_ev={} max_photo_ev={}",
        un.calibration.dmin,
        un.calibration.dmax,
        un.gamma_balance,
        unity.roll.wb,
        unity.roll.exposure,
        unity.photos.iter().map(|p| p.exposure).fold(0f64, f64::max)
    );
    println!(
        "as-shot: dmin={:?} dmax={:?} gamma_balance={:?} roll_wb={:?} roll_ev={} max_photo_ev={}",
        an.calibration.dmin,
        an.calibration.dmax,
        an.gamma_balance,
        as_shot.roll.wb,
        as_shot.roll.exposure,
        as_shot
            .photos
            .iter()
            .map(|p| p.exposure)
            .fold(0f64, f64::max)
    );
    println!(
        "dmin ratio={:?} dmax ratio={:?}",
        an.calibration.dmin / un.calibration.dmin,
        an.calibration.dmax / un.calibration.dmax
    );

    let mut luminance_ratio = Vec::new();
    let mut chroma_difference = Vec::new();
    for i in 0..project.sources.len() {
        assert_eq!(
            unity_samples.1[i].len(),
            as_shot_samples.1[i].len(),
            "frame {i}: different eligible sample populations"
        );
        let unity_pipeline = antitone::adjustment_layers::AdjustmentLayerSnapshot::new(vec![
            antitone::adjustment_layers::AdjustmentLayer::global(unity.photos[i]),
        ])
        .and_then(|layers| {
            antitone::adjustment_layers::AdjustmentLayerPipeline::new(
                un, unity.roll, layers, matrix,
            )
        })
        .unwrap();
        let as_shot_pipeline = antitone::adjustment_layers::AdjustmentLayerSnapshot::new(vec![
            antitone::adjustment_layers::AdjustmentLayer::global(as_shot.photos[i]),
        ])
        .and_then(|layers| {
            antitone::adjustment_layers::AdjustmentLayerPipeline::new(
                an,
                as_shot.roll,
                layers,
                matrix,
            )
        })
        .unwrap();
        let unity_mean = antitone::sampling::mean(
            &unity_samples.1[i]
                .iter()
                .map(|&p| unity_pipeline.apply(p, [0, 0]).map(|v| v.rgb))
                .collect::<Result<Vec<_>, _>>()
                .unwrap(),
        )
        .unwrap();
        let as_shot_mean = antitone::sampling::mean(
            &as_shot_samples.1[i]
                .iter()
                .map(|&p| as_shot_pipeline.apply(p, [0, 0]).map(|v| v.rgb))
                .collect::<Result<Vec<_>, _>>()
                .unwrap(),
        )
        .unwrap();
        let uy = (AP1_TO_XYZ * unity_mean).y;
        let ay = (AP1_TO_XYZ * as_shot_mean).y;
        luminance_ratio.push((uy / ay).log2().abs());
        chroma_difference.push(
            ((unity_mean / uy) - (as_shot_mean / ay))
                .abs()
                .max_element(),
        );
    }
    luminance_ratio.sort_by(f64::total_cmp);
    chroma_difference.sort_by(f64::total_cmp);
    let q = |v: &[f64], p: f64| v[((v.len() - 1) as f64 * p) as usize];
    println!(
        "frame-mean luminance |stops| p50={:.5} p95={:.5} max={:.5}",
        q(&luminance_ratio, 0.5),
        q(&luminance_ratio, 0.95),
        q(&luminance_ratio, 1.)
    );
    println!(
        "frame-mean chroma difference p50={:.5} p95={:.5} max={:.5}",
        q(&chroma_difference, 0.5),
        q(&chroma_difference, 0.95),
        q(&chroma_difference, 1.)
    );
    // Diagnostic bounds, not photographic acceptance: a visibly different analyzed roll should fail.
    assert!(q(&luminance_ratio, 1.) < 0.02, "frame mean differs");
    assert!(q(&chroma_difference, 1.) < 0.05, "frame colour differs");
}
