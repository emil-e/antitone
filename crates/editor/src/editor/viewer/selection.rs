//! Roll membership and navigation are independent of pixel availability.
use crate::project::{Project, SourceId};

#[derive(Default)]
pub(in crate::editor) struct Selection {
    active: Option<SourceId>,
    ids: Vec<SourceId>,
    anchor: Option<SourceId>,
}

pub(in crate::editor) enum Gesture {
    Plain,
    Toggle,
    Range,
}

impl Selection {
    pub(in crate::editor) fn active(&self) -> Option<SourceId> {
        self.active
    }

    pub(in crate::editor) fn contains(&self, id: SourceId) -> bool {
        self.ids.contains(&id)
    }

    pub(in crate::editor) fn active_index(&self, roll: &Project) -> Option<usize> {
        let active = self.active?;
        roll.source_ids().position(|id| id == active)
    }

    pub(super) fn only(&mut self, id: Option<SourceId>) {
        self.active = id;
        self.ids.clear();
        self.ids.extend(id);
        self.anchor = id;
    }

    pub(super) fn activate(&mut self, id: SourceId) {
        if self.contains(id) {
            self.active = Some(id);
        } else {
            self.only(Some(id));
        }
    }

    pub(super) fn select(&mut self, roll: &Project, index: usize, gesture: Gesture) {
        let Some(id) = roll.sources.get(index).map(|s| s.id) else {
            return;
        };
        match gesture {
            Gesture::Plain => {
                self.activate(id);
                self.anchor = Some(id);
            }
            Gesture::Range => {
                let anchor = self.anchor.unwrap_or(id);
                let start = roll.source_ids().position(|s| s == anchor).unwrap_or(index);
                self.ids = roll.sources[start.min(index)..=start.max(index)]
                    .iter()
                    .map(|s| s.id)
                    .collect();
                self.active = Some(anchor);
            }
            Gesture::Toggle if !self.contains(id) => {
                self.ids.push(id);
                self.active.get_or_insert(id);
            }
            Gesture::Toggle if self.ids.len() > 1 => {
                self.ids.retain(|candidate| *candidate != id);
                if self.active == Some(id) {
                    // Prefer a selected successor, then the final selected predecessor.
                    self.active = roll
                        .source_ids()
                        .skip(index + 1)
                        .chain(roll.source_ids().take(index).rev())
                        .find(|id| self.contains(*id));
                }
            }
            Gesture::Toggle => {}
        }
    }

    pub(super) fn step(&mut self, roll: &Project, step: isize) {
        if let Some(index) = self
            .active_index(roll)
            .unwrap_or(0)
            .checked_add_signed(step)
        {
            self.select(roll, index, Gesture::Plain);
        }
    }

    pub(super) fn after_removal(&mut self, roll: &Project, index: usize) {
        self.only(at_or_last(roll, index));
    }

    pub(super) fn restore(&mut self, roll: &Project, photo: Option<SourceId>, index: usize) {
        let Some(active) = photo
            .filter(|id| roll.contains_source(*id))
            .or_else(|| self.active.filter(|id| roll.contains_source(*id)))
            .or_else(|| at_or_last(roll, index))
        else {
            self.only(None);
            return;
        };
        self.ids.retain(|id| roll.contains_source(*id));
        self.activate(active);
        if self.anchor.is_some_and(|id| !roll.contains_source(id)) {
            self.anchor = Some(active);
        }
    }

    #[cfg(test)]
    pub(in crate::editor) fn ids(&self) -> &[SourceId] {
        &self.ids
    }

    #[cfg(test)]
    pub(in crate::editor) fn anchor(&self) -> Option<SourceId> {
        self.anchor
    }
}

fn at_or_last(roll: &Project, index: usize) -> Option<SourceId> {
    roll.sources
        .get(index)
        .or_else(|| roll.sources.last())
        .map(|s| s.id)
}

#[cfg(test)]
mod tests;
