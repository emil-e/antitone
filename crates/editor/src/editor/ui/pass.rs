//! Widget state passes by ownership from one presentation to the next.
use crate::editor::{context::Context, workspace_input::WorkspaceInput};
use std::{
    any::{Any, TypeId},
    cell::RefCell,
    collections::HashMap,
    rc::Rc,
};

type Entries = HashMap<(egui::Id, TypeId), Box<dyn Any>>;

#[derive(Default)]
struct State {
    previous: Entries,
    current: Entries,
}

#[derive(Default)]
pub(in crate::editor) struct Widgets(Rc<RefCell<State>>);

/// Borrowed alongside egui's layout UI. The host opens one pass even when
/// no widgets are presented; only explicitly retained state survives it.
#[must_use]
pub(in crate::editor) struct Pass<'s> {
    pub cx: Context<'s>,
    pub input: WorkspaceInput,
    pub widgets: Widgets,
}

impl Widgets {
    pub(in crate::editor) fn pass<'s>(&self, cx: Context<'s>, input: &WorkspaceInput) -> Pass<'s> {
        let mut state = self.0.borrow_mut();
        let State { previous, current } = &mut *state;
        debug_assert!(previous.is_empty());
        std::mem::swap(previous, current);
        Pass {
            cx,
            input: input.clone(),
            widgets: Self(self.0.clone()),
        }
    }

    #[cfg(test)]
    pub(in crate::editor) fn test_pass(
        &self,
        status: &crate::editor::status::Status,
    ) -> Pass<'static> {
        use crate::editor::{Activities, Editor, UiContext, dialogs::Dialogs};
        let input = WorkspaceInput::default();
        let cx = Context::new(
            UiContext::<Editor>::render_only().executor(),
            &Activities::new(input.clone()),
            &Dialogs::new(input.clone()),
            status,
        );
        self.pass(cx, &input)
    }

    /// A widget can be presented again within the same pass.
    pub(in crate::editor) fn take<T: Any>(&self, id: egui::Id) -> Option<T> {
        let key = (id, TypeId::of::<T>());
        let mut state = self.0.borrow_mut();
        let value = state
            .current
            .remove(&key)
            .or_else(|| state.previous.remove(&key))?;
        Some(*value.downcast::<T>().unwrap())
    }

    pub(in crate::editor) fn retain<T: Any>(&self, id: egui::Id, value: T) {
        let old = self
            .0
            .borrow_mut()
            .current
            .insert((id, TypeId::of::<T>()), Box::new(value));
        drop(old);
    }
}

impl Drop for Pass<'_> {
    fn drop(&mut self) {
        // Release the borrow before running widget destructors.
        let abandoned = std::mem::take(&mut self.widgets.0.borrow_mut().previous);
        drop(abandoned);
    }
}

#[cfg(test)]
mod tests {
    use crate::editor::tests::fixture;
    use std::{cell::Cell, rc::Rc};

    #[test]
    fn the_same_id_can_carry_distinct_resources_until_the_first_unclaimed_pass() {
        struct Resource(Rc<Cell<bool>>);
        impl Drop for Resource {
            fn drop(&mut self) {
                self.0.set(true);
            }
        }

        let editor = fixture();
        let id = egui::Id::new("widget");
        let dropped = Rc::new(Cell::new(false));
        let pass = editor.test_pass();
        pass.widgets.retain(id, Resource(dropped.clone()));
        pass.widgets.retain(id, 1_u8);
        drop(pass);

        let pass = editor.test_pass();
        assert_eq!(pass.widgets.take::<u8>(id), Some(1));
        let value = pass.widgets.take::<Resource>(id).unwrap();
        assert!(pass.widgets.take::<Resource>(id).is_none());
        pass.widgets.retain(id, value);
        drop(pass);
        assert!(!dropped.get());

        drop(editor.test_pass());
        assert!(dropped.get());
    }
}
