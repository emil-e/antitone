use super::*;
#[cfg(feature = "render")]
mod direct;
mod sampling;

#[test]
fn print_readouts_match_source_and_composed_stock_bakes_track_direct_evaluation() {
    pollster::block_on(async {
        let instance = crate::gpu::instance();
        let adapter = instance.request_adapter(&Default::default()).await.unwrap();
        let (device, queue) = crate::gpu::submission::request_device(&adapter, &Default::default())
            .await
            .unwrap();
        let reference =
            crate::colour_treatments::reference::ReferenceTransforms::new(&device, &queue)
                .await
                .unwrap();
        let cancel = AtomicBool::new(false);
        let cases = fixtures().cases;
        let chart_cases = cases
            .iter()
            .filter(|case| chart_stock(&case.negative))
            .count();
        let mut scene = Vec::new();
        let mut expected = Vec::new();
        let mut baked_scene = Vec::new();
        let mut direct_scene = Vec::new();
        let mut baked_count = 0;
        let mut contexts = Vec::new();
        let mut baked_contexts = Vec::new();
        for case in cases {
            let negative = Negative::from_id(&case.negative).unwrap();
            let selection = Selection {
                negative: Some(negative),
                paper: Paper::from_id(&case.paper).unwrap(),
            };
            let model = Model::new(selection, &cancel).unwrap();
            let input = case.input;
            let targets = case.reference_rgb;
            let exr_comparison = matches!(
                (negative.id(), selection.paper.id()),
                (
                    "kodak_exr_50d_5245",
                    "kodak_2383" | "fujifilm_fujiflex" | "kodak_pro_image_ii"
                ) | ("kodak_vision3_50d", "kodak_2383")
            );
            let representative_negative = chart_stock(negative.id())
                || (selection.paper == Paper::default() && negative.id() == "kodak_ektar_100")
                || exr_comparison;
            let baked = if representative_negative {
                baked_count += 1;
                let asset = model
                    .bake(crate::colour_treatments::authoring::DEFAULT_GRID, &cancel)
                    .unwrap();
                crate::colour_treatments::sampling::assert_material_vertices(asset.lut(), |rgb| {
                    model.encoded(rgb)
                });
                Some(asset)
            } else {
                None
            };
            assert_eq!(input.len(), targets.len());
            let Input::Negative(film) = &model.input else {
                unreachable!()
            };
            let pair = data::catalog()
                .pairs
                .iter()
                .find(|p| {
                    p.negative.as_deref() == Some(case.negative.as_str()) && p.paper == case.paper
                })
                .unwrap();
            for (i, ((input, target), dye)) in input
                .into_iter()
                .zip(targets)
                .zip(case.film_density)
                .enumerate()
            {
                let projected = film.printing.sample(dye);
                let direct = film_cmy_to_print_log_raw(film.formation.profile, pair, dye);
                assert!(
                    (projected - direct).abs().max_element() < 1e-5,
                    "{}: sample {i}",
                    selection.name()
                );
                let d = develop_print_morph(model.paper, case.paper_h[i]);
                let rgb = model.scanner.sample(d).map(decode);
                let context = format!("{}: {input:?}", selection.name());
                contexts.push(context.clone());
                scene.push([rgb.x as f32, rgb.y as f32, rgb.z as f32, 1.]);
                expected.push(target);
                if let Some(asset) = &baked {
                    let direct = model.encoded(input).unwrap().map(decode);
                    direct_scene.push([direct.x as f32, direct.y as f32, direct.z as f32, 1.]);
                    let rgb = asset.lut().apply(input).unwrap();
                    baked_scene.push([rgb.x as f32, rgb.y as f32, rgb.z as f32, 1.]);
                    baked_contexts.push(context);
                }
            }
        }
        let errors = |actual: Vec<[f32; 4]>, expected: Vec<DVec3>, contexts: &[String]| {
            assert!(!actual.is_empty());
            assert_eq!(actual.len(), contexts.len());
            assert_eq!(actual.len(), expected.len());
            assert!(actual.iter().flatten().all(|v| v.is_finite()));
            let mut worst = (0., 0);
            for (i, (actual, expected)) in actual.iter().zip(&expected).enumerate() {
                let error = (DVec3::new(actual[0] as f64, actual[1] as f64, actual[2] as f64)
                    - expected)
                    .abs()
                    .max_element();
                if error > worst.0 {
                    worst = (error, i);
                }
            }
            println!(
                "Worst case {}: actual {:?}, source {:?}",
                contexts[worst.1], actual[worst.1], expected[worst.1]
            );
            worst.0
        };
        let count = expected.len();
        let actual = reference.apply(&device, &queue, false, &scene).unwrap();
        let maximum = errors(actual, expected, &contexts);
        println!(
            "{count} executed-source cases, scanner/inverse/native component/reference-GPU maxRGB error {maximum}"
        );
        assert!(
            maximum < 0.01,
            "viewed component approximation error {maximum}"
        );
        assert_eq!(
            baked_count,
            chart_cases + 5,
            "All chart projections plus the Ektar and four EXR comparison bakes"
        );
        let actual = reference
            .apply(&device, &queue, false, &baked_scene)
            .unwrap();
        let direct = reference
            .apply(&device, &queue, false, &direct_scene)
            .unwrap();
        let targets = direct
            .into_iter()
            .map(|p| DVec3::new(p[0] as f64, p[1] as f64, p[2] as f64))
            .collect();
        let maximum = errors(actual, targets, &baked_contexts);
        // Approximation diagnostics are not perceptual acceptance thresholds;
        // judge ordinary gradients through the intended target DRT and encoding.
        println!(
            "{baked_count} provider-sized bakes against direct S4, including tetrahedral resampling: maxRGB error {maximum}"
        );
        assert!(
            maximum < 0.01,
            "composed material approximation error {maximum}"
        );
    });
}
