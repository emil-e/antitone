use super::{Gesture::*, *};
use crate::project::Photo;

fn roll() -> (Project, [PhotoId; 5]) {
    let mut project = Project::default();
    let ids = std::array::from_fn(|index| {
        project
            .add_photo(Photo::from_capture(format!("{index}.dng").into()))
            .unwrap()
    });
    (project, ids)
}

#[test]
fn toggling_the_active_photo_follows_roll_order_and_keeps_the_plain_anchor() {
    let (roll, ids) = roll();
    let mut selection = Selection::default();
    selection.select(&roll, 2, Plain);
    for index in [4, 0, 3] {
        selection.select(&roll, index, Toggle);
        assert_eq!(selection.active(), Some(ids[2]));
    }
    selection.select(&roll, 2, Toggle);
    assert_eq!(selection.active(), Some(ids[3]));
    selection.select(&roll, 3, Toggle);
    assert_eq!(selection.active(), Some(ids[4]));
    selection.select(&roll, 4, Toggle);
    selection.select(&roll, 0, Toggle);
    assert_eq!(selection.ids(), &[ids[0]]);
    assert_eq!(selection.active(), Some(ids[0]));
    selection.select(&roll, 4, Range);
    assert_eq!(selection.active(), Some(ids[2]));
    assert_eq!(selection.ids(), &ids[2..]);
}

#[test]
fn arrows_use_the_current_order_and_plain_selection_rules() {
    let (mut roll, ids) = roll();
    let mut selection = Selection::default();
    selection.select(&roll, 2, Plain);
    selection.select(&roll, 0, Toggle);
    roll.photos.swap(0, 3);
    selection.step(&roll, 1);
    assert_eq!(selection.active(), Some(ids[0]));
    assert_eq!(selection.anchor(), Some(ids[0]));
    assert!(selection.contains(ids[2]));
    selection.step(&roll, 1);
    selection.step(&roll, 1);
    assert_eq!(selection.ids(), &[ids[4]]);
    assert_eq!(selection.active_index(&roll), Some(4));
}

#[test]
fn history_prefers_its_target_then_a_surviving_active_then_the_old_position() {
    let (mut roll, ids) = roll();
    let mut selection = Selection::default();
    selection.select(&roll, 2, Plain);
    selection.select(&roll, 4, Toggle);
    selection.restore(&roll, Some(ids[4]), 2);
    assert_eq!(selection.active(), Some(ids[4]));
    assert_eq!(selection.anchor(), Some(ids[2]));
    roll.photos.remove(2);
    selection.restore(&roll, Some(ids[2]), 4);
    assert_eq!(selection.ids(), &[ids[4]]);
    assert_eq!(selection.anchor(), Some(ids[4]));
    roll.photos.pop();
    selection.restore(&roll, None, 3);
    assert_eq!(selection.active(), Some(ids[3]));
    selection.after_removal(&roll, 1);
    assert_eq!(selection.ids(), &[ids[1]]);
    roll.photos.clear();
    selection.after_removal(&roll, 1);
    assert!(selection.ids().is_empty());
    assert_eq!(selection.active(), None);
    assert_eq!(selection.anchor(), None);
}
