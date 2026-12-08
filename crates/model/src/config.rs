//! The trait that config folder backends implement, and the settings and theme files read through
//! it.

use std::{fmt::Debug, path::PathBuf, sync::Arc, time::Duration};

use anyhow::Result;
use futures::{StreamExt, channel::mpsc};
use gpui::{App, Context, Entity, EventEmitter, Global, Task};

use crate::{Backend, Claims, Failure, Notice, Notices, Origin, Severity, TomlFile, queue::Queue};

/// Calls block, so models run them off the UI thread.
pub trait ConfigBackend: Send + Sync + Debug {
    /// The text of `settings.toml`, empty when there's no file.
    fn read_settings(&self) -> Result<String>;
    /// Replaces `settings.toml` with `text`.
    fn write_settings(&self, text: &str) -> Result<()>;
    /// Where `settings.toml` is, for an editor to open. Creates it empty when there's no file
    /// yet, and never changes one that exists. `None` when the settings aren't on disk.
    fn settings_file(&self) -> Result<Option<PathBuf>>;
    /// Each theme file.
    fn read_themes(&self) -> Result<Vec<TomlFile>>;
    /// The folder the theme files are in, to show and open. `None` when they aren't on disk.
    fn themes_folder(&self) -> Option<PathBuf>;
    /// The text of `trusted.toml`, the repositories Pensive may run code from. Empty when there's
    /// no file.
    fn read_trusted(&self) -> Result<String>;
    /// Replaces `trusted.toml` with `text`.
    fn write_trusted(&self, text: &str) -> Result<()>;
    /// Each project's settings file.
    fn read_projects(&self) -> Result<Vec<TomlFile>>;
    /// Replaces the project settings file called `name`, without `.toml`, creating it when it's
    /// new.
    fn write_project(&self, name: &str, text: &str) -> Result<()>;
    /// Adds a theme file called `name`, without `.toml`. Fails when one by that name exists, so
    /// it never replaces a theme.
    fn write_theme(&self, name: &str, text: &str) -> Result<()>;
    /// Calls `changed` whenever a file might have changed, for as long as the returned value is
    /// kept.
    fn watch(&self, changed: Box<dyn Fn() + Send + Sync>) -> Result<Box<dyn Send>>;
}

pub enum ConfigEvent {
    /// `settings` holds new text from disk.
    SettingsRead,
    /// `themes` holds new files from disk.
    ThemesRead,
    /// `projects` holds new files from disk.
    ProjectsRead,
    /// `trusted` holds new text from disk.
    TrustedRead,
}

/// The settings and theme files as last read from the config folder or written to it.
pub struct ConfigFiles {
    pub settings: String,
    pub themes: Vec<TomlFile>,
    /// Each project's settings file.
    pub projects: Vec<TomlFile>,
    /// The text of `trusted.toml`, once read.
    pub trusted: Option<String>,
    /// Where `themes` are on disk, when they are.
    pub themes_folder: Option<PathBuf>,
    backend: Backend<dyn ConfigBackend>,
    /// Settings text waiting to be written.
    unsaved: Option<String>,
    /// Writes of `settings.toml`, one at a time.
    writes: Queue,
    watching: Option<Box<dyn Send>>,
}

impl EventEmitter<ConfigEvent> for ConfigFiles {}

struct GlobalConfigFiles(Entity<ConfigFiles>);

impl Global for GlobalConfigFiles {}

impl ConfigFiles {
    /// No files yet, reading the config folder through `backend` once `load` is called.
    pub fn new(backend: Arc<dyn ConfigBackend>) -> Self {
        Self {
            settings: String::new(),
            themes: Vec::new(),
            projects: Vec::new(),
            trusted: None,
            themes_folder: backend.themes_folder(),
            backend: Backend::new(backend, Origin::Config),
            unsaved: None,
            writes: Queue::default(),
            watching: None,
        }
    }

    /// The app's config files, unless it has no config folder or stand-in for one.
    pub fn global(cx: &App) -> Option<Entity<Self>> {
        cx.try_global::<GlobalConfigFiles>()
            .map(|files| files.0.clone())
    }

    /// Makes `files` the app's, for the views that open them.
    pub fn set_global(files: Entity<Self>, cx: &mut App) {
        cx.set_global(GlobalConfigFiles(files));
    }

    /// Opens `settings.toml` in the app the system uses for it. Resolves to false when the
    /// settings are only in memory, so there's no file to open. A failure toasts unless `claims`
    /// is claimed then.
    pub fn open_settings(&mut self, claims: &Claims, cx: &mut Context<Self>) -> Task<Result<bool>> {
        let file = self.backend.call(
            Failure::unless_claimed("Couldn't open settings.toml", claims, ()),
            |backend| backend.settings_file(),
            cx,
        );
        cx.spawn(async move |this, cx| {
            let Some(file) = file.await? else {
                return Ok(false);
            };
            // The watch skips a folder that was missing, and opening may have just made it.
            this.update(cx, |this, cx| this.watch(cx))?;
            cx.update(|cx| cx.open_with_system(&file));
            Ok(true)
        })
    }

    /// Reads the files, and reads them again whenever they change. Subscribe before calling it,
    /// so no event is missed.
    pub fn load(&mut self, cx: &mut Context<Self>) {
        self.watch(cx);
        self.reload(cx);
    }

    /// Reads the files again whenever they change, in place of any watch before it.
    fn watch(&mut self, cx: &mut Context<Self>) {
        let (changed, mut changes) = mpsc::unbounded();
        let watch = self.backend.call(
            "Settings won't reload while Pensive runs",
            move |backend| {
                backend.watch(Box::new(move || {
                    changed.unbounded_send(()).ok();
                }))
            },
            cx,
        );
        cx.spawn(async move |this, cx| {
            let Ok(watching) = watch.await else {
                return;
            };
            if this
                .update(cx, |this, _| this.watching = Some(watching))
                .is_err()
            {
                return;
            }
            // Ends when a later watch replaces this one, which drops its sender.
            while changes.next().await.is_some() {
                // One save can be several events. Wait for the rest, then read once.
                cx.background_executor()
                    .timer(Duration::from_millis(50))
                    .await;
                while changes.try_recv().is_ok() {}
                if this.update(cx, |this, cx| this.reload(cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    /// Reads the files again, off the UI thread.
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        let settings = self.backend.call(
            "Couldn't read settings.toml",
            |backend| backend.read_settings(),
            cx,
        );
        let themes = self.backend.call(
            "Couldn't read the themes",
            |backend| backend.read_themes(),
            cx,
        );
        let projects = self.backend.call(
            "Couldn't read the project settings",
            |backend| backend.read_projects(),
            cx,
        );
        let trusted = self.backend.call(
            "Couldn't read the trusted repositories",
            |backend| backend.read_trusted(),
            cx,
        );
        cx.spawn(async move |this, cx| {
            let (settings, themes) = (settings.await.ok(), themes.await.ok());
            let (projects, trusted) = (projects.await.ok(), trusted.await.ok());
            this.update(cx, |this, cx| {
                this.read(settings, themes, cx);
                this.read_projects(projects, cx);
                this.read_trusted(trusted, cx);
            })
            .ok();
        })
        .detach();
    }

    /// Keeps what was read, leaving out a file whose read failed.
    fn read(
        &mut self,
        settings: Option<String>,
        themes: Option<Vec<TomlFile>>,
        cx: &mut Context<Self>,
    ) {
        if let Some(settings) = settings
            && settings != self.settings
        {
            self.settings = settings;
            cx.emit(ConfigEvent::SettingsRead);
        }
        if let Some(themes) = themes
            && themes != self.themes
        {
            self.themes = themes;
            cx.emit(ConfigEvent::ThemesRead);
        }
    }

    /// Keeps the project files read, unless the read failed.
    fn read_projects(&mut self, projects: Option<Vec<TomlFile>>, cx: &mut Context<Self>) {
        if let Some(projects) = projects
            && projects != self.projects
        {
            self.projects = projects;
            cx.emit(ConfigEvent::ProjectsRead);
        }
    }

    /// Keeps the trusted repositories read, unless the read failed.
    fn read_trusted(&mut self, trusted: Option<String>, cx: &mut Context<Self>) {
        if trusted.is_some() && trusted != self.trusted {
            self.trusted = trusted;
            cx.emit(ConfigEvent::TrustedRead);
        }
    }

    /// Writes `text` as `trusted.toml`, off the UI thread.
    pub fn save_trusted(&mut self, text: String, cx: &mut Context<Self>) {
        if self.trusted.as_ref() == Some(&text) {
            return;
        }
        self.trusted = Some(text.clone());
        self.backend
            .call(
                "Couldn't save trusted.toml",
                move |backend| backend.write_trusted(&text),
                cx,
            )
            .detach();
    }

    /// Writes the project settings file called `name`, off the UI thread.
    pub fn save_project(&mut self, name: String, text: String, cx: &mut Context<Self>) {
        match self.projects.iter_mut().find(|taken| taken.name == name) {
            Some(kept) if kept.text == text => return,
            Some(kept) => kept.text = text.clone(),
            None => {
                self.projects
                    .push(TomlFile::new(name.clone(), text.clone()));
                self.projects.sort();
            }
        }
        self.backend
            .call(
                format!("Couldn't save {name}.toml"),
                move |backend| backend.write_project(&name, &text),
                cx,
            )
            .detach();
    }

    /// Adds a theme file called `name`, off the UI thread, then reads the themes again. Fails,
    /// leaving the theme alone, when one by that name exists.
    pub fn add_theme(
        &mut self,
        name: String,
        text: String,
        cx: &mut Context<Self>,
    ) -> Task<Result<()>> {
        let written = self.backend.call(
            "Couldn't save the theme",
            move |backend| {
                backend.write_theme(&name, &text)?;
                backend.read_themes()
            },
            cx,
        );
        cx.spawn(async move |this, cx| {
            let themes = written.await?;
            this.update(cx, |this, cx| this.read(None, Some(themes), cx))
        })
    }

    /// Writes `text` as `settings.toml`, off the UI thread. If the file changed on disk since it
    /// was last read, the user's edit wins: it's read instead and `text` is dropped.
    pub fn save_settings(&mut self, text: String, cx: &mut Context<Self>) {
        // While a write runs, `settings` is about to change, so the same text still needs writing.
        if text == self.settings && !self.writes.is_busy() {
            self.unsaved = None;
            return;
        }
        self.unsaved = Some(text);
        // A write takes the newest text when it starts, so the writes queued behind it find none.
        self.writes.push(
            async move |this, cx| {
                let Ok(Some((text, write))) = this.update(cx, |this, cx| this.write_unsaved(cx))
                else {
                    return;
                };
                let result = write.await;
                this.update(cx, |this, cx| this.written(text, result, cx))
                    .ok();
            },
            cx,
        );
    }

    /// Starts writing the newest unsaved text, if there is any.
    fn write_unsaved(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<(String, Task<Result<Option<String>>>)> {
        let text = self.unsaved.take()?;
        let (last_read, written) = (self.settings.clone(), text.clone());
        let write = self.backend.call(
            "Couldn't save settings.toml",
            move |backend| write_if_unchanged(backend, &last_read, &written),
            cx,
        );
        Some((text, write))
    }

    /// Follows a finished write of `text`. When the file changed on disk first, the file wins.
    fn written(&mut self, text: String, result: Result<Option<String>>, cx: &mut Context<Self>) {
        match result {
            Ok(None) => self.settings = text,
            Ok(Some(on_disk)) => {
                self.unsaved = None;
                self.settings = on_disk;
                let notice = Notice {
                    severity: Severity::Error,
                    origin: Origin::Config,
                    title: "settings.toml changed on disk, so the change made in Pensive wasn't \
                            saved"
                        .into(),
                    detail: None,
                };
                Notices::post(notice, cx);
                cx.emit(ConfigEvent::SettingsRead);
            }
            // The backend reported it.
            Err(_) => {}
        }
    }
}

/// Writes `text` unless the file no longer holds `last_read`. Returns the file's text when it
/// changed.
fn write_if_unchanged(
    backend: &dyn ConfigBackend,
    last_read: &str,
    text: &str,
) -> Result<Option<String>> {
    let on_disk = backend.read_settings()?;
    if on_disk != last_read {
        return Ok(Some(on_disk));
    }
    backend.write_settings(text)?;
    Ok(None)
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, rc::Rc};

    use gpui::{AppContext as _, Entity, TestAppContext};

    use super::*;
    use crate::fixtures::FakeConfig;

    /// The files loaded through `fake`, and a record of the events they sent.
    fn load(
        fake: &Arc<FakeConfig>,
        cx: &mut TestAppContext,
    ) -> (Entity<ConfigFiles>, Rc<RefCell<Vec<String>>>) {
        let files = cx.new(|_| ConfigFiles::new(fake.clone()));
        let events = Rc::new(RefCell::new(Vec::new()));
        cx.update(|cx| {
            let events = events.clone();
            cx.subscribe(&files, move |_, event: &ConfigEvent, _| {
                events.borrow_mut().push(match event {
                    ConfigEvent::SettingsRead => "settings read".into(),
                    ConfigEvent::ThemesRead => "themes read".into(),
                    ConfigEvent::ProjectsRead => "projects read".into(),
                    ConfigEvent::TrustedRead => "trusted read".into(),
                })
            })
            .detach();
        });
        files.update(cx, |files, cx| files.load(cx));
        cx.run_until_parked();
        (files, events)
    }

    #[gpui::test]
    fn load_reads_settings_and_themes(cx: &mut TestAppContext) {
        let fake = Arc::new(FakeConfig::new("density = \"dense\"", &[("nord", "")]));
        let (files, events) = load(&fake, cx);
        files.read_with(cx, |files, _| {
            assert_eq!(files.settings, "density = \"dense\"");
            assert_eq!(files.themes.len(), 1);
        });
        // An empty `trusted.toml` is news too: until it's read, nothing is known to be trusted.
        assert_eq!(
            *events.borrow(),
            ["settings read", "themes read", "trusted read"]
        );
    }

    #[gpui::test]
    fn saving_writes_the_settings(cx: &mut TestAppContext) {
        let fake = Arc::new(FakeConfig::new("", &[]));
        let (files, events) = load(&fake, cx);
        events.borrow_mut().clear();
        files.update(cx, |files, cx| {
            files.save_settings("density = \"dense\"".into(), cx)
        });
        cx.run_until_parked();
        assert_eq!(fake.settings(), "density = \"dense\"");
        assert!(events.borrow().is_empty());
    }

    #[gpui::test]
    fn a_hand_edit_since_the_last_read_wins_over_a_save(cx: &mut TestAppContext) {
        let fake = Arc::new(FakeConfig::new("", &[]));
        let (files, events) = load(&fake, cx);
        fake.edit_settings("theme = \"nord\"");
        files.update(cx, |files, cx| {
            files.save_settings("density = \"dense\"".into(), cx)
        });
        cx.run_until_parked();
        assert_eq!(fake.settings(), "theme = \"nord\"");
        files.read_with(cx, |files, _| {
            assert_eq!(files.settings, "theme = \"nord\"")
        });
        assert_eq!(events.borrow().last().unwrap(), "settings read");
    }

    #[gpui::test]
    fn an_added_theme_is_read_back(cx: &mut TestAppContext) {
        let fake = Arc::new(FakeConfig::new("", &[]));
        let (files, events) = load(&fake, cx);
        events.borrow_mut().clear();
        let added = files.update(cx, |files, cx| {
            files.add_theme("nord".into(), "extends = \"pensive-dark\"\n".into(), cx)
        });
        cx.run_until_parked();
        assert!(cx.foreground_executor().block_test(added).is_ok());
        files.read_with(cx, |files, _| {
            assert_eq!(files.themes[0].name, "nord");
        });
        assert_eq!(*events.borrow(), ["themes read"]);
    }

    #[gpui::test]
    fn changing_a_setting_back_while_it_saves_saves_it_back(cx: &mut TestAppContext) {
        let fake = Arc::new(FakeConfig::new("density = \"calm\"", &[]));
        let (files, _) = load(&fake, cx);
        files.update(cx, |files, cx| {
            files.save_settings("density = \"dense\"".into(), cx)
        });
        while fake.settings() != "density = \"dense\"" {
            cx.executor().tick();
        }
        files.update(cx, |files, cx| {
            files.save_settings("density = \"calm\"".into(), cx)
        });
        cx.run_until_parked();
        assert_eq!(fake.settings(), "density = \"calm\"");
    }
}
