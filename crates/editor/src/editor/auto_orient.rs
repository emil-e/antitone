//! One-shot Photo orientation edits from shared roll analysis.
use super::{
    ActivityOptions, analysis,
    context::Context,
    editing::{ProjectEdit, session::Writer},
    files,
    photo_analysis::Turns,
    tool, ui, viewer,
};
use crate::{
    application::Task, cancellation::Cancellation, geometry::Orientation, processing::NegativeInput,
};
use std::{cell::RefCell, rc::Rc};

const SUPERSEDED: &str = "Auto Orient superseded by another edit";

pub(super) struct AutoOrient {
    writer: Writer,
    viewer: viewer::Handle,
    tools: tool::Tools,
    departure: files::Departure,
    services: analysis::Services,
    task: RefCell<Option<Task<()>>>,
}

impl AutoOrient {
    pub(super) fn new(
        writer: Writer,
        viewer: viewer::Handle,
        tools: tool::Tools,
        leaving: files::Departure,
        services: analysis::Services,
    ) -> Rc<Self> {
        Rc::new(Self {
            writer,
            viewer,
            tools,
            departure: leaving,
            services,
            task: RefCell::default(),
        })
    }

    pub(super) fn running(&self) -> bool {
        self.task
            .borrow()
            .as_ref()
            .is_some_and(|task| !task.is_finished())
    }

    pub(super) fn available(&self, pass: &ui::Pass<'_>) -> bool {
        !pass.input.is_blocked() && self.start_input().is_some()
    }

    fn start_input(&self) -> Option<NegativeInput> {
        let reader = self.writer.reader();
        if !self.tools.vacant() || reader.busy() || self.running() {
            return None;
        }
        let document = reader.accepted().ok()?;
        if document.project.sources.is_empty() {
            return None;
        }
        document
            .project
            .input
            .negative_input()
            .filter(|negative| negative.validate().is_ok())
    }

    pub(super) fn start(self: &Rc<Self>, cx: &Context<'_>) {
        if !cx.input_available() {
            return;
        }
        let Some(inversion) = self.start_input() else {
            return;
        };
        // Claim the edit before region preparation, so even a cache hit cannot
        // overtake a later edit between invocation and the first poll.
        let edit = match self.writer.edit("Auto Orient") {
            Ok(edit) => edit,
            Err(error) => {
                cx.status(format!("Auto Orient unavailable: {error}"));
                return;
            }
        };
        let inputs = self.services.capture();
        let Some(regions) = inputs.regions.prepare(cx) else {
            return;
        };
        let writer = self.writer.clone();
        let owner = Rc::downgrade(self);
        let task = cx.spawn(async move |cx| {
            let Some(regions) = regions.await else {
                cx.request_repaint();
                return;
            };
            let Ok(accepted) = writer.reader().accepted() else {
                return;
            };
            if !writer.owns(&edit) {
                cx.status(SUPERSEDED);
                return;
            }
            let mut document = (*accepted).clone();
            document.spatial_metadata = regions;

            let stop = Cancellation::default();
            let _retire = stop.cancel_on_drop();
            let options = ActivityOptions::new("Orienting roll…").cancellable(
                "Cancel Auto Orient",
                "Cancelling Auto Orient…",
                stop.clone(),
            );
            let Some(activity) = cx.activity(options) else {
                return;
            };
            let result = inputs
                .photo_turns(document, inversion, &stop, Some(activity.reporter()))
                .await;
            drop(activity);
            if let Some(owner) = owner.upgrade() {
                owner.finish(edit, result, stop.is_cancelled(), &cx);
            }
        });
        self.task.replace(task);
    }

    fn finish(
        &self,
        mut edit: ProjectEdit,
        result: Result<Turns, String>,
        cancelled: bool,
        cx: &Context<'_>,
    ) {
        let Ok(document) = self.writer.reader().accepted() else {
            return;
        };
        if cancelled {
            cx.status("Auto Orient cancelled; orientations unchanged");
            return;
        }
        if !self.writer.owns(&edit) {
            cx.status(SUPERSEDED);
            return;
        }
        let turns = match result {
            Ok(turns) => turns,
            Err(reason) => {
                cx.status(format!(
                    "Auto Orient unavailable: {reason}. Orientations unchanged."
                ));
                return;
            }
        };
        // Open and Close have already passed the unsaved-changes decision.
        if self.departure.leaving() {
            cx.status("Auto Orient not applied: leaving this project");
            return;
        }

        let view = self.viewer.current();
        let shown = view.id();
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
        if let Err(error) = result.and_then(|()| self.writer.commit(edit)) {
            cx.status(format!("Auto Orient not applied: {error}"));
            return;
        }
        if changed_visit {
            view.fit();
        }
        cx.status(match (count, skipped) {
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
