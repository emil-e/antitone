use super::*;
use crate::evaluation::Grid;

#[test]
fn output_grid_carries_oriented_source_coordinates_and_declared_pitch() {
    use crate::geometry::{PhotoOrientation, QuarterTurns};
    let composition = Composition::new(
        [11, 17, 9, 7].into(),
        Default::default(),
        PhotoOrientation {
            turns: QuarterTurns::One,
            flips: Default::default(),
        },
    )
    .unwrap();
    let frame = FrameRaster::new(
        composition,
        FramePoint([1., 2.]),
        FramePoint([6., 8.]),
        [5, 3],
    )
    .unwrap();
    let grid = Grid::from(frame);
    assert_eq!(grid.origin, [13., 23.]);
    assert_eq!(grid.axes, [[0., -1.], [2., 0.]]);
    assert_eq!(grid.pitch, [1., 2.]);
    assert_eq!(grid.point([1.5, 1.5]), [16., 21.5]);
}
