//! A `ConfigBackend` that keeps the files in memory instead of in the config folder.

use std::{path::PathBuf, sync::Mutex};

use anyhow::{Result, bail};

use crate::ConfigBackend;

#[derive(Debug, Default)]
pub struct FakeConfig {
    settings: Mutex<String>,
    themes: Mutex<Vec<(String, String)>>,
    projects: Mutex<Vec<(String, String)>>,
    trusted: Mutex<String>,
}

impl FakeConfig {
    pub fn new(settings: &str, themes: &[(&str, &str)]) -> Self {
        Self {
            settings: Mutex::new(settings.into()),
            themes: Mutex::new(
                themes
                    .iter()
                    .map(|(name, text)| (name.to_string(), text.to_string()))
                    .collect(),
            ),
            projects: Mutex::default(),
            trusted: Mutex::default(),
        }
    }

    /// Adds a project settings file, the way saving it in an editor would.
    pub fn edit_project(&self, name: &str, text: &str) {
        self.write_project(name, text).unwrap();
    }

    /// `trusted.toml` as it is now.
    pub fn trusted(&self) -> String {
        self.trusted.lock().unwrap().clone()
    }

    /// Changes `trusted.toml` the way saving it in an editor would.
    pub fn edit_trusted(&self, text: &str) {
        *self.trusted.lock().unwrap() = text.into();
    }

    /// `settings.toml` as it is now.
    pub fn settings(&self) -> String {
        self.settings.lock().unwrap().clone()
    }

    /// Changes `settings.toml` the way saving it in an editor would.
    pub fn edit_settings(&self, text: &str) {
        *self.settings.lock().unwrap() = text.into();
    }
}

impl ConfigBackend for FakeConfig {
    fn read_settings(&self) -> Result<String> {
        Ok(self.settings())
    }

    fn write_settings(&self, text: &str) -> Result<()> {
        self.edit_settings(text);
        Ok(())
    }

    fn settings_file(&self) -> Result<Option<PathBuf>> {
        Ok(None)
    }

    fn read_trusted(&self) -> Result<String> {
        Ok(self.trusted())
    }

    fn write_trusted(&self, text: &str) -> Result<()> {
        self.edit_trusted(text);
        Ok(())
    }

    fn read_themes(&self) -> Result<Vec<(String, String)>> {
        Ok(self.themes.lock().unwrap().clone())
    }

    fn read_projects(&self) -> Result<Vec<(String, String)>> {
        Ok(self.projects.lock().unwrap().clone())
    }

    fn write_project(&self, name: &str, text: &str) -> Result<()> {
        let mut projects = self.projects.lock().unwrap();
        projects.retain(|(taken, _)| taken != name);
        projects.push((name.into(), text.into()));
        projects.sort();
        Ok(())
    }

    fn themes_folder(&self) -> Option<PathBuf> {
        None
    }

    fn write_theme(&self, name: &str, text: &str) -> Result<()> {
        let mut themes = self.themes.lock().unwrap();
        if themes.iter().any(|(taken, _)| taken == name) {
            bail!("{name}.toml already exists");
        }
        themes.push((name.into(), text.into()));
        themes.sort();
        Ok(())
    }

    fn watch(&self, _: Box<dyn Fn() + Send + Sync>) -> Result<Box<dyn Send>> {
        Ok(Box::new(()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::contract;

    #[test]
    fn keeps_the_config_contract() {
        contract::config(&FakeConfig::default());
    }
}
