//! A `.toml` file read from a folder of them, such as the themes.

/// Sorts by name.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct TomlFile {
    /// The file's name without `.toml`.
    pub name: String,
    pub text: String,
}

impl TomlFile {
    pub fn new(name: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            text: text.into(),
        }
    }
}
