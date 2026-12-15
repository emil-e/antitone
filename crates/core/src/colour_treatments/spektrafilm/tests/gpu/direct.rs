use super::*;
use crate::{
    colour_treatments::LutChain,
    evaluation::{self, CellRegion, Domain, Grid, Region, Source, Tiling, Value},
    rendering::OutputTarget,
};

struct Row(Vec<[f32; 4]>);

impl Source for Row {
    fn domain(&self) -> Domain {
        Domain {
            bounds: Some(CellRegion::new([0, 0], [self.0.len() as u32, 1])),
            grid: Grid::axis_aligned([0.; 2], [1.; 2]),
        }
    }

    fn read(&self, region: CellRegion) -> Result<Vec<[f32; 4]>, crate::evaluation::Error> {
        assert_eq!((region.y, region.height), (0, 1));
        Ok(self.0[region.x as usize..region.right() as usize].to_vec())
    }
}

fn source(values: impl Iterator<Item = DVec3>) -> Value {
    evaluation::source(Arc::new(Row(values
        .map(|v| [v.x as f32, v.y as f32, v.z as f32, 1.])
        .collect())))
}

#[derive(Deserialize)]
struct Benchmark {
    fitting_anchors: std::collections::BTreeMap<String, Vec<Anchor>>,
    holdout_anchors: std::collections::BTreeMap<String, Vec<Anchor>>,
}

#[derive(Deserialize)]
struct Anchor {
    ap1_ratios: DVec3,
    #[serde(rename = "Y")]
    luminance: f64,
}

#[test]
fn direct_paper_gpu_output_matches_the_accepted_bake() {
    let authored: Benchmark = serde_json::from_str(include_str!(
        "../../../../../../../assets/looks/direct-paper-calibration.json"
    ))
    .unwrap();
    let probes = bake_probes();
    let probe_count = probes.linear_ap1.len();
    assert!(probe_count > 0);
    let paths = authored
        .fitting_anchors
        .values()
        .chain(authored.holdout_anchors.values())
        .flatten()
        .flat_map(|anchor| {
            let y = crate::color::AP1_TO_XYZ.row(1);
            let grey = DVec3::splat(anchor.luminance);
            let colour = anchor.ap1_ratios * (anchor.luminance / y.dot(anchor.ap1_ratios));
            [0.17, 0.43, 0.81].into_iter().flat_map(move |chroma| {
                [-0.83, -0.32, 0.13, 0.67].into_iter().map(move |ev: f64| {
                    (grey.lerp(colour, chroma) * ev.exp2()).as_vec3().as_dvec3()
                })
            })
        });
    let points: Vec<_> = probes
        .linear_ap1
        .iter()
        .map(|p| p.as_vec3().as_dvec3())
        .chain(paths)
        .collect();
    assert!(points.len() > probe_count);
    let (_device, queue, renderer) = crate::photographic::test_support::render_context();
    let p3 = OutputTarget::DisplayP3;
    let target = renderer.drt(p3);
    let rgb_to_xyz = p3.rgb_to_xyz();
    let white = rgb_to_xyz * DVec3::ONE;
    let lab = |p: [f32; 4]| {
        let xyz = rgb_to_xyz * DVec3::new(p[0].into(), p[1].into(), p[2].into());
        let knee: f64 = 6. / 29.;
        let f = (xyz / white).map(|v| {
            if v > knee.powi(3) {
                v.cbrt()
            } else {
                v / (3. * knee * knee) + 4. / 29.
            }
        });
        DVec3::new(116. * f.y - 16., 500. * (f.x - f.y), 200. * (f.y - f.z))
    };
    let input = source(points.iter().copied());
    let domain = input.domain();
    let read = |image: Value| {
        let evaluation = renderer.evaluation();
        let bounds = domain.finite().unwrap();
        let request = evaluation
            .request(
                image,
                Region {
                    bounds,
                    grid: domain.grid,
                },
                Tiling { tile: [128, 1] },
            )
            .unwrap();
        let mut result = vec![[f32::NAN; 4]; points.len()];
        let complete = evaluation
            .read(
                &queue,
                &request,
                || false,
                |region, pixels| {
                    result[region.x as usize..region.right() as usize].copy_from_slice(pixels);
                    Ok(())
                },
            )
            .unwrap();
        assert!(complete.is_some());
        assert!(result.iter().flatten().all(|v| v.is_finite()));
        result
    };
    let cancel = AtomicBool::new(false);
    for paper in Paper::all() {
        let model = Model::new(
            Selection {
                negative: None,
                paper,
            },
            &cancel,
        )
        .unwrap();
        let continuous = source(points.iter().map(|&x| {
            model
                .encoded(x)
                .unwrap()
                .map(crate::photographic::stages::look::decode)
        }));
        let continuous = read(target.apply(continuous).unwrap());
        let asset = model
            .bake(crate::colour_treatments::authoring::DEFAULT_GRID, &cancel)
            .unwrap();
        crate::colour_treatments::sampling::assert_material_vertices(asset.lut(), |rgb| {
            model.encoded(rgb)
        });
        let chain = LutChain {
            lut: None,
            reproduction: Some(Arc::new(asset)),
        };
        let image = crate::photographic::graph::display_output(
            input.clone(),
            &chain,
            renderer.looks(),
            target,
        )
        .unwrap();
        let baked = read(image);
        let expected = &probes.papers[paper.id()].display_p3_lab;
        assert_eq!(expected.len(), probe_count);
        for (index, (&pixel, &expected)) in baked[..probe_count].iter().zip(expected).enumerate() {
            let error = (lab(pixel) - expected).length();
            assert!(
                error < 0.02,
                "{} at {:?}: GPU bake differs from the accepted 65³ output by {error} ΔE76",
                paper.id(),
                points[index]
            );
        }

        let mut errors: Vec<_> = baked
            .iter()
            .zip(&continuous)
            .enumerate()
            .skip(probe_count)
            .map(|(i, (&a, &b))| (i, (lab(a) - lab(b)).length()))
            .collect();
        errors.sort_unstable_by(|a, b| a.1.total_cmp(&b.1));
        let p95 = errors[(95 * errors.len()).div_ceil(100) - 1].1;
        let &(index, worst) = errors.last().unwrap();

        // Report the approximation separately from conformance to the accepted bake.
        println!(
            "{}: continuous vs 65³ p95 ΔE76 {p95}, worst {worst} at {:?}",
            paper.id(),
            points[index]
        );
    }
}
