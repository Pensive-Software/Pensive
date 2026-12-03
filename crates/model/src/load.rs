//! Something a model reads off the UI thread: still being read, read, or failed with why.

use gpui::SharedString;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Load<T> {
    Loading,
    Ready(T),
    /// Why the read failed, as the notice it posted says.
    Failed(SharedString),
}

impl<T> Load<T> {
    /// What was read, once it has been.
    pub fn ready(&self) -> Option<&T> {
        match self {
            Load::Ready(value) => Some(value),
            Load::Loading | Load::Failed(_) => None,
        }
    }

    pub fn map<U>(self, f: impl FnOnce(T) -> U) -> Load<U> {
        match self {
            Load::Loading => Load::Loading,
            Load::Ready(value) => Load::Ready(f(value)),
            Load::Failed(why) => Load::Failed(why),
        }
    }

    /// `error` as a failure, worded as its notice is.
    pub(crate) fn failed(error: &anyhow::Error) -> Self {
        Load::Failed(format!("{error:#}").into())
    }
}
