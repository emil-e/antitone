use super::editing::ProjectVersion;
use super::*;

const HISTORY_LIMIT: usize = 100;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Direction {
    Undo,
    Redo,
}

impl Direction {
    fn verb(self) -> &'static str {
        match self {
            Self::Undo => "Undo",
            Self::Redo => "Redo",
        }
    }
}

struct Entry {
    before: ProjectVersion,
    after: ProjectVersion,
    label: &'static str,
    photo: Option<SourceId>,
}

#[derive(Default)]
pub(super) struct History {
    undo: Vec<Entry>,
    redo: Vec<Entry>,
    group: Option<egui::Id>,
    // A gesture with no net change must preserve the redo branch it started from.
    group_redo: Option<Vec<Entry>>,
}

struct Restored {
    before: ProjectVersion,
    label: &'static str,
    photo: Option<SourceId>,
}

impl History {
    fn entry(&self, direction: Direction) -> Option<&Entry> {
        match direction {
            Direction::Undo => self.undo.last(),
            Direction::Redo => self.redo.last(),
        }
    }

    fn record(
        &mut self,
        before: ProjectVersion,
        after: ProjectVersion,
        label: &'static str,
        photo: Option<SourceId>,
        group: Option<egui::Id>,
    ) {
        if before == after {
            return;
        }
        if self.group != group || group.is_none() {
            self.finish_group();
            if group.is_some() {
                self.group_redo = Some(std::mem::take(&mut self.redo));
            }
        }
        self.redo.clear();
        if group.is_some()
            && self.group == group
            && let Some(entry) = self.undo.last_mut()
            && entry.after == before
            && entry.photo == photo
        {
            entry.after = after;
        } else {
            self.undo.push(Entry {
                before,
                after,
                label,
                photo,
            });
            if group.is_none() && self.undo.len() > HISTORY_LIMIT {
                self.undo.remove(0);
            }
        }
        self.group = group;
    }

    pub(super) fn control_initial(
        &self,
        id: egui::Id,
        photo: Option<SourceId>,
        current: &ProjectVersion,
    ) -> Option<ProjectVersion> {
        self.undo
            .last()
            .filter(|entry| {
                self.group == Some(id) && entry.photo == photo && entry.after == *current
            })
            .map(|entry| entry.before.clone())
    }

    pub(super) fn finish_control(&mut self, id: egui::Id) {
        if self.group == Some(id) {
            self.finish_group();
        }
    }

    pub(super) fn finish_group(&mut self) {
        if self.group.take().is_some() {
            if self
                .undo
                .last()
                .is_some_and(|entry| entry.before == entry.after)
            {
                self.undo.pop();
                self.redo = self.group_redo.take().unwrap_or_default();
            }
            self.group_redo = None;
            if self.undo.len() > HISTORY_LIMIT {
                self.undo.remove(0);
            }
        }
    }

    fn restore(&mut self, accepted: &mut ProjectVersion, direction: Direction) -> Option<Restored> {
        self.finish_group();
        let (from, to) = match direction {
            Direction::Undo => (&mut self.undo, &mut self.redo),
            Direction::Redo => (&mut self.redo, &mut self.undo),
        };
        let entry = from.pop()?;
        let target = match direction {
            Direction::Undo => entry.before.clone(),
            Direction::Redo => entry.after.clone(),
        };
        let restored = Restored {
            before: std::mem::replace(accepted, target),
            label: entry.label,
            photo: entry.photo,
        };
        to.push(entry);
        Some(restored)
    }

    pub(super) fn rebase(&mut self, old: Option<&std::path::Path>, new: Option<&std::path::Path>) {
        for entry in self
            .undo
            .iter_mut()
            .chain(&mut self.redo)
            .chain(self.group_redo.iter_mut().flatten())
        {
            document::rebase_project(&mut entry.before, old, new);
            document::rebase_project(&mut entry.after, old, new);
        }
    }
}

impl Editor {
    #[cfg(test)]
    pub(super) fn history_snapshot(&mut self) -> ProjectVersion {
        self.document.state.project.clone()
    }

    pub(super) fn record_edit(
        &mut self,
        before: ProjectVersion,
        label: &'static str,
        photo: Option<SourceId>,
    ) {
        self.record_edit_in_group(before, label, photo, None);
    }

    pub(super) fn record_edit_in_group(
        &mut self,
        before: ProjectVersion,
        label: &'static str,
        photo: Option<SourceId>,
        group: Option<egui::Id>,
    ) {
        if before == self.document.state.project {
            return;
        }
        let after = self.document.state.project.clone();
        self.document
            .history
            .record(before, after, label, photo, group);
    }

    pub(super) fn history_available(&self) -> bool {
        !self.workspace_input.is_blocked() && !self.editing() && !self.allow_close
    }

    pub(super) fn restore_history(&mut self, direction: Direction, cx: &UiContext<'_, Self>) {
        if !self.history_available() {
            return;
        }
        self.document.history.finish_group();
        if self.document.history.entry(direction).is_none() {
            return;
        }
        let previous_index = self.document.active_index().unwrap_or(0);
        let Restored {
            before,
            label,
            photo,
        } = {
            let document = &mut self.document;
            document
                .history
                .restore(&mut document.state.project, direction)
                .expect("history entry selected in this transaction")
        };
        self.document.roll_order.drag = None;
        // Replaying a permutation reveals the saved order without replacing the visit.
        let project = &self.document.state.project;
        let reordered = before.sources.len() == project.sources.len()
            && before.source_ids().ne(project.source_ids())
            && {
                let previous: std::collections::HashMap<_, _> = before
                    .sources
                    .iter()
                    .map(|source| (source.id, source))
                    .collect();
                project
                    .sources
                    .iter()
                    .all(|source| previous.get(&source.id) == Some(&source))
            };
        if reordered {
            self.document.roll_order.sort = Default::default();
        }
        self.document
            .sampling_inputs
            .retain(&self.document.state, &self.document.initialization);
        let selected = photo
            .filter(|id| project.contains_source(*id))
            .or(self
                .document
                .visit
                .current_source
                .filter(|id| project.contains_source(*id)))
            .or_else(|| {
                let last = project.sources.len().saturating_sub(1);
                project
                    .sources
                    .get(previous_index.min(last))
                    .map(|source| source.id)
            });
        let next = selected.and_then(|id| self.document.source_input(id).ok());
        let stage_changed = before.input.is_negative() != self.document.project.input.is_negative();
        let same_visit = !stage_changed
            && self.document.visit.current_source == selected
            && (reordered
                || match (&next, &self.document.visit.canvas.ready) {
                    (Some(input), Some(ready)) => {
                        input.matches(&ready.path, &ready.file, &ready.record)
                    }
                    (Some(input), None) => self
                        .document
                        .visit
                        .source
                        .input
                        .as_ref()
                        .is_some_and(|current| current.same_request(input)),
                    (None, _) => true,
                });
        if !same_visit {
            if self.document.visit.current_source == selected {
                self.reinterpret_photo();
                if let Some(selected) = selected {
                    self.start_source_acquisition(selected, cx);
                }
            } else {
                self.activate_photo(selected, cx);
            }
        }
        if stage_changed {
            self.retire_input_mode();
        }
        self.document
            .roll_selection
            .reconcile(&self.document.state.project, selected);
        self.acquire_working(cx);
        self.status = format!("{} {label}", direction.verb());
    }

    pub(super) fn history_label(&self, direction: Direction) -> Option<&'static str> {
        self.document
            .history
            .entry(direction)
            .map(|entry| entry.label)
    }
}

#[cfg(test)]
mod acquisition_tests;
#[cfg(test)]
mod tests;
