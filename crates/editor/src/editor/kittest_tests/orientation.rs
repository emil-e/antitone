use super::*;

#[test]
fn pending_preview_pixels_follow_turn_and_flip_buttons_before_source_completion() {
    editor_harness_with_gpu(true, |mut h, _, device, queue| {
        h.update(|editor| {
            editor.set_cache_limits(cache_limits::CacheLimits {
                cpu_bytes: 64 << 20,
                gpu_bytes: 64 << 20,
            });
        });
        h.enter(|editor, cx| {
            editor.add_raws(vec![fixture("patches.dng"), fixture("bare-light.dng")], cx)
        });
        wait_for(&mut h, |editor| {
            !editor.interaction_blocked() && editor.document.view().loaded().is_some()
        });
        let first = h.read(|editor| editor.document.accepted().project.sources[0].id);
        wait_for(&mut h, |editor| {
            editor
                .document
                .accepted()
                .source_key(first)
                .ok()
                .and_then(|key| editor.document.cache.get_proxy(&key))
                .is_some()
        });
        stage(&mut h, "Photo");
        let mut held = settling::HeldPhoto::revisit(&h, first);
        h.enter(|editor, cx| {
            let second = editor.document.accepted().project.sources[1].id;
            editor.browse_photo(second, cx);
            editor.browse_photo(first, cx);
        });
        held.wait_entered(&mut h);
        wait_for(&mut h, |editor| {
            editor.displayed_frame().is_some()
                && editor
                    .document
                    .view()
                    .preview()
                    .fallback
                    .rendered()
                    .is_some()
        });
        h.render().unwrap();
        assert!(
            h.query_by_role_and_label(
                egui::accesskit::Role::ProgressIndicator,
                "Preparing photo view"
            )
            .is_some()
        );
        let read_preview = |editor: &Editor| {
            assert!(editor.document.view().loading());
            assert!(editor.document.view().loaded().is_none());
            let paint = editor.displayed_frame().unwrap();
            let displayed = paint.view();
            let photo_view = editor.document.view();
            let photo_preview = photo_view.preview();
            let preview = photo_preview.fallback.rendered().unwrap();
            assert!(Arc::ptr_eq(displayed, preview));
            let image = &preview.texture();
            (
                [
                    image.linear.width() as usize,
                    image.linear.height() as usize,
                ],
                crate::preview_readback::image_pixels(&device, &queue, image),
            )
        };
        let (mut size, mut pixels) = h.read(read_preview);
        assert_ne!(size[0], size[1], "turns must change the fixture's aspect");
        assert!(
            pixels
                .iter()
                .any(|pixel| (pixel[0] - pixels[0][0]).abs() > 0.1),
            "the fixture must distinguish transformed pixels from a no-op"
        );
        for label in [
            "Turn right",
            "Turn left",
            "Flip horizontal",
            "Flip vertical",
        ] {
            let role = egui::accesskit::Role::Button;
            h.get_by_role_and_label(role, label).scroll_to_me();
            h.step();
            let button = h.get_by_role_and_label(role, label);
            assert!(!button.accesskit_node().is_disabled());
            button.click();
            h.step();
            h.step();
            h.render().unwrap();
            let (next_size, next_pixels) = h.read(read_preview);
            let [width, height] = size;
            let expected_size = if label.starts_with("Turn") {
                [height, width]
            } else {
                size
            };
            assert_eq!(next_size, expected_size, "{label}");
            for y in 0..height {
                for x in 0..width {
                    // Exact displayed-axis permutations, independent of production geometry.
                    let [next_x, next_y] = match label {
                        "Turn right" => [height - 1 - y, x],
                        "Turn left" => [y, width - 1 - x],
                        "Flip horizontal" => [width - 1 - x, y],
                        "Flip vertical" => [x, height - 1 - y],
                        _ => unreachable!(),
                    };
                    let expected = pixels[y * width + x];
                    let actual = next_pixels[next_y * next_size[0] + next_x];
                    for channel in 0..4 {
                        assert!(
                            (actual[channel] - expected[channel]).abs() < 3e-5,
                            "{label} at {x},{y}: {actual:?} vs {expected:?}"
                        );
                    }
                }
            }
            size = next_size;
            pixels = next_pixels;
        }
        held.release();
        wait_for(&mut h, |editor| !editor.document.view().loading());
        h.read(|editor| {
            let orientation = editor.photo_orientation();
            assert!(orientation.flip_horizontal && orientation.flip_vertical);
            assert_eq!(
                editor
                    .document
                    .accepted()
                    .project
                    .source(editor.document.view().id().unwrap())
                    .unwrap()
                    .orientation,
                Some(orientation)
            );
        });
    });
}
