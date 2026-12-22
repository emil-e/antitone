//! One-shot Photo orientation edits from shared roll analysis.
use super::{ActivityOptions, Editor, UiContext, photo_analysis::Turns};
use crate::{
    cancellation::Cancellation, geometry::Orientation, processing::NegativeInput, project::SourceId,
};
use std::collections::HashMap;

type Targets = HashMap<SourceId, Option<Orientation>>;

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
        let targets: Targets = self
            .document
            .accepted()
            .project
            .sources
            .iter()
            .map(|source| (source.id, source.orientation))
            .collect();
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
                    if !roll_matches(editor, &targets)
                        || editor.auto_orient_inversion() != Some(inversion)
                    {
                        editor
                            .status
                            .set("Auto Orient not applied: the roll changed");
                        return None;
                    }
                    let activity = editor.activities.start(
                        ActivityOptions::new("Orienting roll…").cancellable(
                            "Cancel Auto Orient",
                            "Cancelling Auto Orient…",
                            stop.clone(),
                        ),
                    );
                    let work = editor.prepare_photo_turns(stop.clone(), Some(activity.reporter()));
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
                } else {
                    editor.finish_auto_orient(&targets, result.as_ref());
                }
            });
        });
    }

    fn finish_auto_orient(&mut self, targets: &Targets, result: Result<&Turns, &String>) {
        let turns = match result {
            Ok(turns) => turns,
            Err(reason) => {
                self.status.set(format!(
                    "Auto Orient unavailable: {reason}. Orientations unchanged."
                ));
                return;
            }
        };
        if !roll_matches(self, targets) || !self.photo_turns_current(turns) {
            self.status.set("Auto Orient not applied: the roll changed");
            return;
        }

        let mut changes = HashMap::new();
        let mut skipped = 0;
        let document = self.document.accepted();
        for source in &document.project.sources {
            let current = document.photo_orientation_for(source);
            let target = turns.poses.get(&source.id).and_then(|&target| {
                (targets[&source.id] == source.orientation).then_some(())?;
                rotation_to(current, target)
            });
            match target {
                Some(target) if target != current => {
                    changes.insert(source.id, target);
                }
                Some(_) => {}
                None => skipped += 1,
            }
        }
        let count = changes.len();
        if count > 0 {
            // Open and Close have already passed the unsaved-changes decision.
            if self.document.files.opening() || self.allow_close {
                self.status
                    .set("Auto Orient not applied: leaving this project");
                return;
            }
            let changed_visit = self
                .document
                .view()
                .id()
                .is_some_and(|id| changes.contains_key(&id));
            let result = self.edit_project("Auto Orient").and_then(|mut edit| {
                edit.update(|project| {
                    for source in &mut project.sources {
                        if let Some(&pose) = changes.get(&source.id) {
                            source.orientation = Some(pose);
                        }
                    }
                })?;
                self.commit_project(edit)
            });
            if let Err(error) = result {
                self.status.set(format!("Auto Orient not applied: {error}"));
                return;
            }
            if changed_visit {
                self.document.view().fit();
            }
        }
        self.status.set(match (count, skipped) {
            (0, 0) => "No turns needed".into(),
            (0, _) => format!("No turns applied; {skipped} photos skipped"),
            (_, 0) => format!("Auto-oriented {count} photos"),
            (_, _) => format!("Auto-oriented {count} photos; {skipped} skipped"),
        });
    }
}

fn roll_matches(editor: &Editor, targets: &Targets) -> bool {
    let document = editor.document.accepted();
    let ids = document.project.source_ids();
    ids.len() == targets.len() && ids.into_iter().all(|id| targets.contains_key(&id))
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
