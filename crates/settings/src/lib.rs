//! Declared settings, and the store that holds the settings file's text and the values in it.
//!
//! Each crate declares the settings it reads as `static`s and passes them to
//! `Settings::declare`. The store does no I/O. The app hands it the file's text and writes back
//! `Settings::source` when it changes.

mod scope;
mod setting;
mod store;

pub use scope::Scope;
pub use setting::{
    AnySetting, Category, Choice, Control, ControlState, Folder, Note, Page, Setting, ShownWhen,
};
pub use store::{PROJECT_TABLE, SelectAction, Settings, bad_value};
