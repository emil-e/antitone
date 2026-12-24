use super::*;
#[cfg(feature = "render")]
mod direct;
mod sampling;

#[test]
fn printing_matches_source_and_composed_stock_bakes_track_direct_evaluation() {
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
            let representative_negative = negative.id() == "kodak_portra_400"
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
            for ((input, target), dye) in input.into_iter().zip(targets).zip(case.film_density) {
                // Spektrafilm's supplied dye coefficients isolate the printing,
                // readout and inverse reference from Antitone's S4 formation.
                let paper_h = film.printing.sample(dye);
                let d = develop_print_morph(model.paper, paper_h);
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
            Paper::all().len() + 5,
            "each medium plus the Ektar and four EXR comparison bakes"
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
