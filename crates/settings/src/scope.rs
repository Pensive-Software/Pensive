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

    /// The scopes the open windows show.
    pub fn shown(cx: &App) -> impl Iterator<Item = Scope> + '_ {
        cx.try_global::<WindowScopes>()
            .into_iter()
            .flat_map(|scopes| scopes.0.values().copied())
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
