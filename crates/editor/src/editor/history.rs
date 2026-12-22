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
}

pub(super) struct Restored {
    pub before: ProjectVersion,
    pub label: &'static str,
    pub photo: Option<SourceId>,
}

impl History {
    pub(super) fn label(&self, direction: Direction) -> Option<&'static str> {
        match direction {
            Direction::Undo => self.undo.last(),
            Direction::Redo => self.redo.last(),
        }
        .map(|entry| entry.label)
    }

    pub(super) fn record(
        &mut self,
        before: ProjectVersion,
        after: ProjectVersion,
        label: &'static str,
        photo: Option<SourceId>,
    ) {
        if before == after {
            return;
        }
        self.redo.clear();
        self.undo.push(Entry {
            before,
            after,
            label,
            photo,
        });
        if self.undo.len() > HISTORY_LIMIT {
            self.undo.remove(0);
        }
    }

    pub(super) fn restore(
        &mut self,
        accepted: &mut ProjectVersion,
        direction: Direction,
    ) -> Option<Restored> {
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

    pub(super) fn adopt_written_locators(&mut self, written: &Document) {
        for entry in self.undo.iter_mut().chain(&mut self.redo) {
            written.adopt_written_locators(&mut entry.before);
            written.adopt_written_locators(&mut entry.after);
        }
    }

    #[cfg(test)]
    fn depths(&self) -> (usize, usize) {
        (self.undo.len(), self.redo.len())
    }
}

impl Editor {
    #[cfg(test)]
    pub(super) fn history_snapshot(&self) -> ProjectVersion {
        self.document.accepted().project.clone()
    }

    #[cfg(test)]
    pub(super) fn record_edit(
        &mut self,
        before: ProjectVersion,
        label: &'static str,
        photo: Option<SourceId>,
    ) {
        self.document.editing.record_edit(before, label, photo);
    }

    pub(super) fn history_available(&self) -> bool {
        !self.workspace_input.is_blocked() && !self.editing() && !self.allow_close
    }

    pub(super) fn restore_history(&mut self, direction: Direction, cx: &UiContext<'_, Self>) {
        if !self.history_available() {
            return;
        }
        let previous_index = self.document.active_index().unwrap_or(0);
        let Restored {
            before,
            label,
            photo,
        } = match self.document.editing.restore(direction) {
            Ok(Some(restored)) => restored,
            Ok(None) => return,
            Err(error) => {
                self.status
                    .set(format!("{} rejected: {error}", direction.verb()));
                return;
            }
        };
        self.document.roll_order.drag = None;
        self.document.retain_source_evidence();
        let accepted = self.document.accepted();
        let project = &accepted.project;
        let selected = photo
            .filter(|id| project.contains_source(*id))
            .or(self
                .document
                .viewer
                .id()
                .filter(|id| project.contains_source(*id)))
            .or_else(|| {
                let last = project.sources.len().saturating_sub(1);
                project
                    .sources
                    .get(previous_index.min(last))
                    .map(|source| source.id)
            });
        let stage_changed = before.input.is_negative() != project.input.is_negative();
        self.reconcile_source_visit(selected, cx);
        if stage_changed {
            self.retire_input_mode();
        } else if before.input.is_colour_negative() != project.input.is_colour_negative()
            || before.input.illumination() != project.input.illumination()
        {
            self.retire_film_measurements();
        }
        self.document.roll_selection.reconcile(project, selected);
        self.status.set(format!("{} {label}", direction.verb()));
    }

    pub(super) fn history_label(&self, direction: Direction) -> Option<&'static str> {
        self.document.editing.label(direction)
    }
}

#[cfg(test)]
mod acquisition_tests;
#[cfg(test)]
mod tests;
