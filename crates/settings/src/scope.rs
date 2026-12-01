//! Which settings a read or an edit goes through: everyone's, or one project's over them.

use gpui::{App, Global};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Scope {
    #[default]
    Everywhere,
    /// A project's settings, by the id the app gives the project, over everyone's.
    Project(usize),
}

/// The scope reads go through.
#[derive(Default)]
struct Reading(Scope);

impl Global for Reading {}

impl Scope {
    /// The scope reads go through now.
    pub fn reading(cx: &App) -> Self {
        cx.try_global::<Reading>()
            .map_or_else(Self::default, |reading| reading.0)
    }

    /// Makes reads go through this scope. A window sets it to its project each time it draws, so
    /// every setting read while it draws follows that project. Nothing observes it, so setting it
    /// that often costs nothing.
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
