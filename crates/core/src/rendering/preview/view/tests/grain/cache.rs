use super::*;
use crate::photographic::test_inputs::AuthoredPhotograph;

fn candidate(
    device: &wgpu::Device,
    source: Arc<PreparedRaster>,
    film: GrainSettings,
    photo: AdjustmentLayerSettings,
    previous: Option<&Arc<DisplayFrame>>,
) -> Arc<DisplayFrame> {
    let snapshot =
        AdjustmentLayerSnapshot::new(vec![crate::adjustment_layers::AdjustmentLayer::global(
            photo,
        )])
        .unwrap();
    let grade = Arc::new(
        AuthoredPhotograph::new(
            &device.limits(),
            InputSettings::Digital {},
            RollSettings::default(),
            snapshot.clone(),
            source.spec.matrix(),
            source.spec.area,
        )
        .unwrap(),
    );
    let input = AuthoredPhotograph::from(grade).with_definition(
        crate::photographic::graph::authoring::Assembly::emulation(
            film,
            Default::default(),
            source.spec.frame().composition.crop().size,
            17,
        )
        .unwrap(),
    );
    DisplayFrame::new(device, source, &input, OutputTarget::Srgb, previous).unwrap()
}

fn field(view: &DisplayFrame) -> crate::evaluation::Image<crate::evaluation::ImageLayout> {
    cached_field(view).unwrap()
}

#[test]
fn halation_strength_refreshes_pixels_but_reuses_completed_grain_at_fixed_support() {
    pollster::block_on(async {
        let (device, queue, renderer, kernels) = context().await;
        let base = configured_probe(
            &device,
            &renderer,
            &kernels,
            ProbeConfig {
                impulse: true,
                ..Default::default()
            },
            17,
        );
        let source = base.product.as_ref().unwrap().fixture_input();
        let make = |strength, previous: &Arc<DisplayFrame>| {
            let input = AuthoredPhotograph::new(
                &device.limits(),
                InputSettings::Digital {},
                RollSettings::default(),
                AdjustmentLayerSnapshot::new(vec![]).unwrap(),
                source.spec.matrix(),
                source.spec.area,
            )
            .unwrap()
            .with_definition(
                crate::photographic::graph::authoring::Assembly::emulation(
                    GrainSettings {
                        enabled: true,
                        size: 2. / 6000. * 100.,
                        image_sigma: 2. / 6000. * 100.,
                        ..Default::default()
                    },
                    crate::photographic::stages::halation::HalationSettings {
                        enabled: true,
                        size: 0.02,
                        strength,
                    },
                    source.spec.frame().composition.crop().size,
                    17,
                )
                .unwrap(),
            );
            DisplayFrame::new(
                &device,
                source.clone(),
                &input,
                OutputTarget::Srgb,
                Some(previous),
            )
            .unwrap()
        };
        let first = make(0.2, &base);
        let first_field = field(&first);
        first.ensure_submitted(&device, &queue, &|| {});
        let pixels = read(&device, &queue, first.product.as_ref().unwrap().pixels());
        let noise = read(&device, &queue, first_field.as_buffer().unwrap());
        assert!(field_is_ready(&first, &first_field));
        let first_buffer = first_field.as_buffer().unwrap().clone();
        drop(first_field);
        let changed = make(0.8, &first);
        let changed_field = field(&changed);
        assert_eq!(&first_buffer, changed_field.as_buffer().unwrap());
        assert!(field_is_ready(&changed, &changed_field));
        changed.ensure_submitted(&device, &queue, &|| {});
        assert_eq!(
            noise,
            read(&device, &queue, changed_field.as_buffer().unwrap())
        );
        let rendered = read(&device, &queue, changed.product.as_ref().unwrap().pixels());
        assert!(
            pixels
                .iter()
                .zip(rendered)
                .any(|(a, b)| (a[1] - b[1]).abs() > 1e-5),
            "nonconstant fixture must expose the halation edit"
        );
    });
}

#[test]
fn grain_gpu_encoded_field_survives_owner_retirement_before_submission() {
    pollster::block_on(async {
        let (device, queue, renderer, kernels) = context().await;
        let view = probe_view(&device, &queue, &renderer, &kernels, [2., 1.], true, 17);
        let weak_view = Arc::downgrade(&view);
        let weak_field = Arc::downgrade(&field(&view).image);
        let output = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("deferred film result"),
            size: (N * N * 16) as u64,
            usage: wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        let graded = view.product.as_ref().unwrap();
        let context = graded.context();
        let evaluation = PreparedRaster::evaluation(context, graded.definition.clone()).unwrap();
        let source = graded.argument.as_ref().unwrap().supplied.clone();
        let recording = context
            .record(evaluation, context.materializations(), vec![source])
            .unwrap();
        recording
            .encode_result(&device, &mut encoder, &output)
            .unwrap();
        drop(view);
        assert!(weak_view.upgrade().is_none());
        assert!(
            weak_field.upgrade().is_some(),
            "the alternate recording reuses the pending field"
        );
        drop(recording);
        assert!(weak_field.upgrade().is_none());
        queue.submit([encoder.finish()]);
        let pixels = read(&device, &queue, &output);
        assert!(
            pixels
                .iter()
                .all(|p| p[3] == 8. && p[..3].iter().all(|v| v.is_finite()))
        );
        let (low, high) = pixels
            .iter()
            .map(|p| p[0])
            .fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), x| {
                (lo.min(x), hi.max(x))
            });
        assert!(
            high - low > 0.0001,
            "deferred execution must generate and consume the grain field"
        );
    });
}

#[test]
fn grain_gpu_reuses_grain_across_amount_colour_and_grade_edits() {
    pollster::block_on(async {
        let (device, queue, renderer, kernels) = context().await;
        // Keep acquisition layout fixed while changing Size, so the field-key assertion
        // cannot pass merely because insufficient support forced a different raster.
        let base = configured_probe(
            &device,
            &renderer,
            &kernels,
            ProbeConfig {
                impulse: true,
                ..Default::default()
            },
            17,
        );
        let source = base.product.as_ref().unwrap().fixture_input();
        let settings = GrainSettings {
            enabled: true,
            size: 2. / 6000. * 100.,
            image_sigma: 2. / 6000. * 100.,
            amount: 0.1,
            colour: 0.8,
        };
        let photo = AdjustmentLayerSettings {
            exposure: 0.5,
            ..Default::default()
        };
        let zero = candidate(
            &device,
            source.clone(),
            GrainSettings {
                amount: 0.,
                ..settings
            },
            AdjustmentLayerSettings::default(),
            Some(&base),
        );
        let cold_zero = candidate(
            &device,
            source.clone(),
            GrainSettings {
                amount: 0.,
                ..settings
            },
            AdjustmentLayerSettings::default(),
            None,
        );
        assert!(
            cached_field(&cold_zero).is_none(),
            "omitted grain does not allocate a field; warm reuse may retain an existing value"
        );
        drop(cold_zero);
        assert!(cached_field(&zero).is_none());
        zero.ensure_submitted(&device, &queue, &|| {});
        assert!(
            !field_is_ready(&base, &field(&base)),
            "zero Amount must not compute or mark an uninitialized field ready"
        );
        let edited = candidate(&device, source.clone(), settings, photo, Some(&zero));
        let pending = field(&base);
        let edited_input = field(&edited);
        assert_eq!(pending.as_buffer(), edited_input.as_buffer());
        assert!(!field_is_ready(&base, &pending));

        // Encoding alone is not initialization, including when a different photographic view
        // shares the field. A deferred/abandoned UI encoder must not poison later publication.
        reject_view_submission(&queue, &base);
        assert!(!field_is_ready(&edited, &edited_input));
        let edited_field = edited_input.as_buffer().unwrap().clone();
        edited.ensure_submitted(&device, &queue, &|| {});
        assert!(field_is_ready(&base, &pending));
        let cached = read(&device, &queue, edited.product.as_ref().unwrap().pixels());
        let generated = read(&device, &queue, &edited_field);
        let variance = settings
            .parameters([6000; 2])
            .unwrap()
            .unwrap()
            .channel_variance(1.);
        // Red/blue are flat; green carries the impulse. Verify refreshed photographic
        // and colour uniforms per pixel, independently of a small crop's random mean.
        assert_eq!(
            generated.len(),
            cached.len(),
            "grain is integrated on presentation cells"
        );
        for (index, pixel) in cached.iter().enumerate() {
            let grain = generated[index];
            for c in [0, 2] {
                let g = grain[1] as f64 + 2. * settings.colour * (grain[c] - grain[1]) as f64;
                let expected = 0.18
                    * 2_f64.sqrt()
                    * (settings.amount * g - 0.5 * settings.amount.powi(2) * variance[c]).exp();
                assert!((pixel[c] as f64 / expected - 1.).abs() < 0.000003);
            }
        }
        assert!(generated.iter().flatten().all(|g| g.is_finite()));
        assert!(generated.iter().any(|g| (g[0] - g[1]).abs() > 0.1));
        assert!(generated.iter().any(|g| g[0].abs() > 0.1));

        drop(zero);
        let warm_settings = GrainSettings {
            amount: 0.075,
            colour: 0.3,
            ..settings
        };
        let warm = candidate(
            &device,
            source.clone(),
            warm_settings,
            AdjustmentLayerSettings::default(),
            Some(&edited),
        );
        let warm_field = field(&warm).as_buffer().unwrap().clone();
        assert_eq!(edited_field, warm_field);
        drop(base);
        drop(edited);
        warm.ensure_submitted(&device, &queue, &|| {});
        let warm_pixels = read(&device, &queue, warm.product.as_ref().unwrap().pixels());
        let cold_renderer = crate::render_fixture::RenderFixture::new(&device, &queue)
            .await
            .unwrap();
        let cold_source = Arc::new(PreparedRaster::from_neutral_samples(
            source.spec.clone(),
            cold_renderer,
            kernels.clone(),
            source.pixels().clone(),
        ));
        let cold = candidate(
            &device,
            cold_source,
            warm_settings,
            AdjustmentLayerSettings::default(),
            None,
        );
        assert_ne!(&warm_field, field(&cold).as_buffer().unwrap());
        cold.ensure_submitted(&device, &queue, &|| {});
        let cold_pixels = read(&device, &queue, cold.product.as_ref().unwrap().pixels());
        assert_eq!(warm_pixels, cold_pixels);
        assert_ne!(
            warm_pixels, cached,
            "field reuse must not reuse the previous photographic output"
        );

        let softer = candidate(
            &device,
            source.clone(),
            GrainSettings {
                image_sigma: warm_settings.image_sigma * 1.2,
                ..warm_settings
            },
            AdjustmentLayerSettings::default(),
            Some(&warm),
        );
        assert_eq!(
            &warm_field,
            field(&softer).as_buffer().unwrap(),
            "independent image softness reuses the selected field"
        );
        softer.ensure_submitted(&device, &queue, &|| {});
        let softer_pixels = read(&device, &queue, softer.product.as_ref().unwrap().pixels());
        assert!(
            warm_pixels
                .iter()
                .zip(softer_pixels)
                .any(|(a, b)| (a[1] - b[1]).abs() > 1e-5),
            "the impulse must expose omitted image-sigma edits"
        );

        let resized = candidate(
            &device,
            source.clone(),
            GrainSettings {
                size: settings.size * 1.5,
                image_sigma: settings.size * 1.5,
                ..settings
            },
            photo,
            Some(&warm),
        );
        assert_ne!(&warm_field, field(&resized).as_buffer().unwrap());
        let other_source = independent_image(&source);
        assert!(!Arc::ptr_eq(&source, &other_source));
        let other = candidate(&device, other_source, warm_settings, photo, Some(&warm));
        let other_field = field(&other).as_buffer().unwrap().clone();
        assert_eq!(warm_field, other_field);
        other.ensure_submitted(&device, &queue, &|| {});
        assert_eq!(
            read(&device, &queue, &warm_field),
            read(&device, &queue, &other_field),
            "reacquiring a source must retain its grain realization"
        );

        let mut shifted_spec = source.spec.clone();
        let mut shifted_frame = shifted_spec.frame();
        shifted_frame.min.0 = shifted_frame.min.0.map(|x| x + 8.);
        shifted_frame.max.0 = shifted_frame.max.0.map(|x| x + 8.);
        shifted_spec = shifted_spec
            .with_frame(shifted_frame)
            .unwrap()
            .with_sample_window(source.spec.input_region().unwrap());
        let shifted_source = Arc::new(PreparedRaster::from_neutral_samples(
            shifted_spec,
            renderer,
            kernels,
            source.pixels().clone(),
        ));
        let shifted = candidate(
            &device,
            shifted_source,
            warm_settings,
            AdjustmentLayerSettings::default(),
            Some(&warm),
        );
        let shifted_field = field(&shifted).as_buffer().unwrap().clone();
        assert_ne!(warm_field, shifted_field);
        shifted.ensure_submitted(&device, &queue, &|| {});
        let a = read(&device, &queue, &warm_field);
        let b = read(&device, &queue, &shifted_field);
        let size = warm.spec.frame().output.map(|n| n as usize);
        for y in 0..size[1] - 8 {
            for x in 0..size[0] - 8 {
                assert_eq!(a[(y + 8) * size[0] + x + 8], b[y * size[0] + x]);
            }
        }
    });
}

#[test]
fn grain_retention_limits_and_budget_reduction_preserve_rendered_pixels() {
    pollster::block_on(async {
        let (device, queue, renderer, kernels) = context().await;
        let baseline = configured_probe(&device, &renderer, &kernels, ProbeConfig::default(), 17);
        let baseline_field = field(&baseline);
        baseline.ensure_submitted(&device, &queue, &|| {});
        let expected = read(&device, &queue, baseline.product.as_ref().unwrap().pixels());
        assert!(field_is_ready(&baseline, &baseline_field));
        let no_grain = configured_probe(
            &device,
            &renderer,
            &kernels,
            ProbeConfig {
                amount: 0.,
                ..Default::default()
            },
            17,
        );
        no_grain.ensure_submitted(&device, &queue, &|| {});
        let control = read(&device, &queue, no_grain.product.as_ref().unwrap().pixels());
        assert!(
            expected
                .iter()
                .zip(control)
                .any(|(a, b)| (a[0] - b[0]).abs() > 1e-4),
            "fixture must detect omitted grain"
        );
        renderer.evaluation().set_retention_limit(0);
        assert_eq!(renderer.evaluation().retained_bytes(), 0);
        let refreshed = configured_probe(&device, &renderer, &kernels, ProbeConfig::default(), 17);
        refreshed.ensure_submitted(&device, &queue, &|| {});
        assert_eq!(
            read(
                &device,
                &queue,
                refreshed.product.as_ref().unwrap().pixels()
            ),
            expected
        );
        assert_eq!(renderer.evaluation().retained_bytes(), 0);

        for bytes in [0, 1] {
            let uncached_renderer = crate::render_fixture::RenderFixture::new_with_cache_policy(
                &device,
                &queue,
                crate::evaluation::CachePolicy {
                    generated_bytes: bytes,
                },
            )
            .await
            .unwrap();
            for _ in 0..2 {
                let view = configured_probe(
                    &device,
                    &uncached_renderer,
                    &kernels,
                    ProbeConfig::default(),
                    17,
                );
                assert!(
                    cached_field(&view).is_some(),
                    "a live recording owns its required field independently of optional retention"
                );
                view.ensure_submitted(&device, &queue, &|| {});
                assert_eq!(
                    read(&device, &queue, view.product.as_ref().unwrap().pixels()),
                    expected
                );
                assert_eq!(uncached_renderer.evaluation().retained_bytes(), 0);
            }
        }
    });
}
