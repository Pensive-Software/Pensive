//! Which settings a read or an edit goes through: everyone's, or one project's over them.

use std::collections::HashMap;

use gpui::{App, Global, Window, WindowId};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Scope {
    #[default]
    Everywhere,
    /// A project's settings, by the id the app gives the project, over everyone's.
    Project(usize),
}

/// The scope each open window reads through.
#[derive(Default)]
struct WindowScopes(HashMap<WindowId, Scope>);

impl Global for WindowScopes {}

/// The scope reads that name no window go through.
#[derive(Default)]
struct Reading(Scope);

impl Global for Reading {}

impl Scope {
    /// The scope of the project `window` shows, or everyone's while it shows none.
    pub fn of(window: &Window, cx: &App) -> Self {
        cx.try_global::<WindowScopes>()
            .and_then(|scopes| scopes.0.get(&window.window_handle().window_id()))
            .copied()
            .unwrap_or_default()
    }

    /// Makes this the scope of the project `window` shows, until the window closes. Its root view
    /// sets it whenever the project changes and each time it draws.
    pub fn show_in(self, window: &Window, cx: &mut App) {
        let id = window.window_handle().window_id();
        let Some(scopes) = cx.try_global::<WindowScopes>() else {
            cx.on_window_closed(|cx, id| {
                cx.global_mut::<WindowScopes>().0.remove(&id);
            })
            .detach();
            cx.set_global(WindowScopes(HashMap::from([(id, self)])));
            return;
        };
        if scopes.0.get(&id) != Some(&self) {
            cx.global_mut::<WindowScopes>().0.insert(id, self);
        }
    }

    /// The scope reads that name no window go through: the drawing window's, or one a control set
    /// with [`Scope::while_reading`]. At any other time it's the last one set, which may be
    /// another window's, so code that has a window or knows its project reads through that.
    pub fn reading(cx: &App) -> Self {
        cx.try_global::<Reading>()
            .map_or_else(Self::default, |reading| reading.0)
    }

    /// Makes reads that name no window go through this scope. A window sets it to its project
    /// each time it draws. Nothing observes it, so setting it that often costs nothing.
    pub fn read(self, cx: &mut App) {
        if Self::reading(cx) != self {
            cx.set_global(Reading(self));
        }
    }

    /// Runs `run` with reads going through this scope, then sends them back through the one before.
    pub fn while_reading<R>(self, cx: &mut App, run: impl FnOnce(&mut App) -> R) -> R {
        let before = Self::reading(cx);
        self.read(cx);
        let result = run(cx);
        before.read(cx);
        result
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Empty, TestAppContext};

    use super::*;

    #[gpui::test]
    fn a_window_reads_its_scope_until_it_closes(cx: &mut TestAppContext) {
        let window = cx.add_window(|_, _| Empty);
        let shown = window
            .update(cx, |_, window, cx| {
                Scope::Project(4).show_in(window, cx);
                Scope::of(window, cx)
            })
            .unwrap();
        assert_eq!(shown, Scope::Project(4));
        window
            .update(cx, |_, window, _| window.remove_window())
            .unwrap();
        cx.run_until_parked();
        cx.update(|cx| assert!(cx.global::<WindowScopes>().0.is_empty()));
    }
}
