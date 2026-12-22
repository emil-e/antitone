//! A live photo adjustment and a batch draft compete for the same edit slot.
use super::{Action, Album, TestApplication, browse, surface, with_album};
use crate::{
    Error,
    editor::{
        editing::{ProjectEdit, session::Writer},
        history::Direction::{Redo, Undo},
        ui::{self, test_support::pointer},
    },
    project::{AdjustmentLayerId, SourceId},
};
use std::{sync::Arc, time::Duration};

struct Exposure {
    writer: Writer,
    photo: SourceId,
    target: crate::editor::editing::session::PhotoTarget,
    layer: AdjustmentLayerId,
    gesture: Option<ProjectEdit>,
}

impl Exposure {
    fn show(&mut self, ui: &mut egui::Ui) -> Result<egui::Rect, Error> {
        let project = self.writer.reader().effective()?;
        let mut ev = project
            .source(self.photo)?
            .adjustment_layers
            .as_ref()
            .and_then(|layers| layers.get(self.layer))
            .ok_or(Error::InvalidParameter("missing exposure layer"))?
            .adjustment
            .grade
            .exposure;
        let row = ui::ParameterRow::exposure().show(ui, &mut ev);
        if row.edit.cancelled {
            self.gesture = None;
        } else {
            if row.edit.changed {
                let mut edit = match self.gesture.take() {
                    Some(edit) => edit,
                    None => self.writer.edit_photo("Exposure", self.target.clone())?,
                };
                edit.try_update(|project| {
                    project
                        .source_mut(self.photo)?
                        .adjustment_layers
                        .as_mut()
                        .ok_or(Error::InvalidParameter("missing adjustment layers"))?
                        .edit(self.layer, |layer| layer.grade.exposure = ev)
                })?;
                self.gesture = Some(edit);
            }
            if !row.edit.active
                && let Some(edit) = self.gesture.take()
            {
                self.writer.commit(edit)?;
            }
        }
        Ok(row.slider.rect)
    }
}

#[test]
fn preview_follows_the_drag_and_atomic_crop_acceptance_preserves_the_single_exposure_step() {
    with_album(|app, mut crop, regions| {
        let reader = crop.writer.reader();
        let initial = reader.accepted().unwrap();
        let [peer, target] = [0, 1].map(|i| initial.project.sources[i].id);
        browse(app, target);
        app.enter(|album, cx| {
            crop.start_review(
                vec![peer, target],
                album.regions.clone(),
                &album.context(cx),
            )
            .unwrap()
        });
        app.run_until(Duration::from_secs(30), |_| crop.reviewing());
        let draft = crop.snapshot().unwrap();
        assert_eq!(draft.entries.len(), 2);

        let mut exposure = Exposure {
            writer: crop.writer.clone(),
            photo: target,
            target: crop.viewer.current().edit_target(),
            layer: initial
                .project
                .source(target)
                .unwrap()
                .adjustment_layers
                .as_ref()
                .unwrap()
                .records()[0]
                .id,
            gesture: None,
        };
        let original = reader.photograph(target).unwrap();
        assert_eq!(original.grade.layers()[0].grade.exposure, 0.);
        let ctx = egui::Context::default();
        ui::configure_fonts(&ctx);
        let mut adjust = |events| {
            let mut track = None;
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(640., 400.),
                )),
                events,
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                track = Some(exposure.show(ui).unwrap());
            });
            output.textures_delta.clear();
            track.unwrap()
        };

        let track = adjust(vec![]);
        let start = track.center() + egui::vec2(track.width() * 0.1, 0.);
        let end = track.center() + egui::vec2(track.width() * 0.3, 0.);
        adjust(pointer(start, true));
        let first = reader.photograph(target).unwrap();
        assert!(first.grade.layers()[0].grade.exposure > 0.);
        let apply = |app: &TestApplication<'_, Album>| {
            app.enter(|album, cx| {
                album
                    .host
                    .handle()
                    .action(Action::Primary, &album.context(cx));
            })
        };
        apply(app);
        assert!(crop.active(), "a live exposure owns the edit");
        adjust(vec![egui::Event::PointerMoved(end)]);
        let last = reader.photograph(target).unwrap();
        assert!(last.grade.layers()[0].grade.exposure > first.grade.layers()[0].grade.exposure);
        assert_eq!(reader.photograph(peer).unwrap().grade, original.grade);
        assert!(Arc::ptr_eq(&reader.accepted().unwrap(), &initial));
        app.read(|album| assert_eq!(album.editing.label(Undo), None));
        assert_eq!(crop.viewer.current().photograph().unwrap(), last);
        let mut frame = surface();
        frame(app, vec![]);
        adjust(pointer(end, false));
        let graded = reader.accepted().unwrap();
        assert_eq!(reader.photograph(target).unwrap().grade, last.grade);
        app.read(|album| assert_eq!(album.editing.label(Undo), Some("Exposure")));
        assert_ne!(graded.project, initial.project);
        assert!(
            graded
                .project
                .sources
                .iter()
                .all(|source| source.crop.is_none())
        );

        apply(app);
        assert!(!crop.active());
        let cropped = reader.accepted().unwrap();
        assert_eq!(reader.photograph(target).unwrap().grade, last.grade);
        for entry in &draft.entries {
            assert!(entry.draft.is_some());
            assert_eq!(
                cropped.project.source(entry.source).unwrap().crop,
                entry.draft
            );
        }
        assert!(
            draft
                .apply(
                    &crop.writer,
                    regions.ready(),
                    crop.viewer.current().selected()
                )
                .is_err(),
            "proposals no longer match their input crops"
        );
        app.read(|album| {
            let editing = &album.editing;
            assert_eq!(editing.label(Undo), Some("Auto-crop"));
            assert!(editing.restore(Undo).unwrap().is_some());
            assert_eq!(editing.accepted().project, graded.project);
            assert!(editing.restore(Undo).unwrap().is_some());
            assert_eq!(editing.accepted().project, initial.project);
            assert!(editing.restore(Undo).unwrap().is_none());
            assert!(editing.restore(Redo).unwrap().is_some());
            assert!(editing.restore(Redo).unwrap().is_some());
            assert_eq!(editing.accepted().project, cropped.project);
        });
    });
}
