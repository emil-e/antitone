use super::tests::template;
use super::weak_fixtures::{patch_surface, soft_surface};
use super::*;

#[test]
fn concentrating_the_same_boundary_density_in_one_short_patch_does_not_certify_a_side() {
    for correlated in [false, true] {
        let mut measured = 0;
        for seed in 1001..1017 {
            let (capture, _, scene, frame) = patch_surface(seed, 0.04, correlated, 3);
            let side = directional::measure(
                &capture,
                &scene.roles(&capture),
                &frame,
                1,
                template(capture.size, [16., 112., 12., 84.]).exterior[1],
            );
            measured += usize::from(side.measured());
        }
        assert!(
            measured <= 1,
            "{measured}/16 concentrated cues admitted; correlated={correlated}"
        );
    }
}

#[test]
fn weak_optically_soft_edges_can_be_unresolved_without_becoming_contradictions() {
    for blur in [2., 4., 6.] {
        for seed in 1001..1017 {
            let (capture, _, scene, frame) = soft_surface(seed, blur);
            let side = directional::measure(
                &capture,
                &scene.roles(&capture),
                &frame,
                1,
                template(capture.size, [16., 112., 12., 84.]).exterior[1],
            );
            assert!(!side.contradiction, "blur {blur} seed {seed}");
        }
    }
}
