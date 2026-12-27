//! One-shot Photo orientation edits from shared roll analysis.
use super::{ActivityOptions, Editor, UiContext, editing::ProjectEdit, photo_analysis::Turns};
use crate::{cancellation::Cancellation, geometry::Orientation, processing::NegativeInput};

const SUPERSEDED: &str = "Auto Orient superseded by another edit";

impl Editor {
    pub(super) fn can_auto_orient(&self) -> bool {
        self.auto_orient_start_input().is_some()
    }

    fn auto_orient_start_input(&self) -> Option<NegativeInput> {
        if self.interaction_blocked()
            || self.dialogs.is_open()
            || self.has_hosted_tool()
            || self.editing()
            || self.document.auto_orient.is_some()
            || self.document.accepted().project.sources.is_empty()
        {
            return None;
        }
        self.auto_orient_inversion()
    }

    pub(super) fn auto_orient_roll(&mut self, cx: &UiContext<'_, Self>) {
        let Some(inversion) = self.auto_orient_start_input() else {
            return;
        };
        let writer = self.document.editing.writer();
        let edit = match writer.edit("Auto Orient") {
            Ok(edit) => edit,
            Err(error) => {
                self.status.set(format!("Auto Orient unavailable: {error}"));
                return;
            }
        };
        let Some(regions) = self.regions().prepare(&self.context(cx)) else {
            return;
        };
        self.document.auto_orient = cx.spawn(move |cx| async move {
            if regions.await.is_none() {
                cx.update(|editor| editor.document.auto_orient = None);
                return;
            }
            let stop = Cancellation::default();
            let _retire = stop.cancel_on_drop();
            let setup = cx
                .update(|editor| {
                    if !writer.owns(&edit) {
                        editor.status.set(SUPERSEDED);
                        return None;
                    }
                    let activity = editor.activities.start(
                        ActivityOptions::new("Orienting roll…").cancellable(
                            "Cancel Auto Orient",
                            "Cancelling Auto Orient…",
                            stop.clone(),
                        ),
                    );
                    let work = editor.prepare_photo_turns(
                        inversion,
                        stop.clone(),
                        Some(activity.reporter()),
                    );
                    Some((activity, work))
                })
                .flatten();
            let Some((activity, work)) = setup else {
                cx.update(|editor| editor.document.auto_orient = None);
                return;
            };
            let result = if let Some(work) = work {
                work.await
            } else {
                Err("photo analysis is unavailable".into())
            };
            drop(activity);
            cx.update(|editor| {
                editor.document.auto_orient = None;
                if stop.is_cancelled() {
                    editor
                        .status
                        .set("Auto Orient cancelled; orientations unchanged");
                } else if !writer.owns(&edit) {
                    editor.status.set(SUPERSEDED);
                } else {
                    editor.finish_auto_orient(edit, result);
                }
            });
        });
    }

    fn finish_auto_orient(&mut self, mut edit: ProjectEdit, result: Result<Turns, String>) {
        let turns = match result {
            Ok(turns) => turns,
            Err(reason) => {
                self.status.set(format!(
                    "Auto Orient unavailable: {reason}. Orientations unchanged."
                ));
                return;
            }
        };
        // Open and Close have already passed the unsaved-changes decision.
        if self.document.files.opening() || self.allow_close {
            self.status
                .set("Auto Orient not applied: leaving this project");
            return;
        }

        let document = self.document.accepted();
        let shown = self.document.view().id();
        let mut changed_visit = false;
        let mut count = 0;
        let mut skipped = 0;
        let result = edit.update(|project| {
            for source in &mut project.sources {
                let current = document.photo_orientation_for(source);
                let target = turns
                    .get(&source.id)
                    .and_then(|&pose| rotation_to(current, pose));
                match target {
                    Some(target) if target != current => {
                        source.orientation = Some(target);
                        changed_visit |= shown == Some(source.id);
                        count += 1;
                    }
                    Some(_) => {}
                    None => skipped += 1,
                }
            }
        });
        if let Err(error) = result.and_then(|()| self.commit_project(edit)) {
            self.status.set(format!("Auto Orient not applied: {error}"));
            return;
        }
        if changed_visit {
            self.document.view().fit();
        }
        self.status.set(match (count, skipped) {
            (0, 0) => "No turns needed".into(),
            (0, _) => format!("No turns applied; {skipped} photos skipped"),
            (_, 0) => format!("Auto-oriented {count} photos"),
            (_, _) => format!("Auto-oriented {count} photos; {skipped} skipped"),
        });
    }
}

fn rotation_to(current: Orientation, proposed: Orientation) -> Option<Orientation> {
    let mut turned = current;
    // Test only quarter-turns in the current representation, preserving mirror parity.
    let mut equivalent = proposed;
    equivalent.turn_clockwise();
    equivalent.turn_clockwise();
    equivalent.flip_horizontal = !equivalent.flip_horizontal;
    equivalent.flip_vertical = !equivalent.flip_vertical;
    for _ in 0..4 {
        if turned == proposed || turned == equivalent {
            return Some(turned);
        }
        turned.turn_clockwise();
    }
    None
}

#[cfg(test)]
mod tests;
