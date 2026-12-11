//! The Languages category in Settings: for each group of languages a server analyzes, whether a
//! server runs, which one when there's a choice, and each server's own options. Every project
//! follows them, and can change them for itself.
//!
//! The settings are made from the servers the backend offers, once, before the settings file
//! loads, so they live as long as the app.

use std::collections::HashMap;

use gpui::{App, Entity, Global};
use model::{Projects, ServerChoices, ServerOption, ServerProvider};
use settings::{AnySetting, Category, Choice, Control, Page, Scope, Setting, Settings, ShownWhen};

pub(crate) static CATEGORY: Category = Category::new(
    "Languages",
    "Language servers, and the settings each one has",
);

/// The settings made for the backend's servers.
struct LanguageSettings {
    groups: Vec<GroupSettings>,
    options: Vec<OptionSetting>,
}

impl Global for LanguageSettings {}

struct GroupSettings {
    /// The group's ID.
    id: String,
    /// Whether a server analyzes the group.
    on: &'static Setting<bool>,
    /// Which server does, when the group has more than one.
    server: Option<&'static Setting<String>>,
}

/// One of a server's options.
struct OptionSetting {
    provider: String,
    key: String,
    setting: &'static Setting<String>,
}

/// Lists a page in Languages for each group of languages `providers` analyze. Declaring them
/// again, as a mock does in a running app, keeps the ones already made.
pub fn declare_settings(providers: &[ServerProvider], cx: &mut App) {
    if cx.has_global::<LanguageSettings>() {
        return;
    }
    let mut groups: Vec<Vec<&ServerProvider>> = Vec::new();
    for provider in providers {
        match groups
            .iter_mut()
            .find(|servers| servers[0].group.id == provider.group.id)
        {
            Some(servers) => servers.push(provider),
            None => groups.push(vec![provider]),
        }
    }
    let mut made = LanguageSettings {
        groups: Vec::new(),
        options: Vec::new(),
    };
    for servers in groups {
        let group = &servers[0].group;
        let page = Page::new(&CATEGORY, leak(group.name.clone()));
        let on = forever(Setting {
            key: leak(format!("languages.{}.language_server", group.id)),
            name: "Language server",
            description: leak(format!(
                "Diagnostics, hints, hovers and go to definition in {} files",
                group.name
            )),
            default: true,
            control: Control::Switch(|_, _| {
                [
                    Choice::new(false, "Off").note(
                        "These files keep their syntax colors, without diagnostics, hints or go \
                         to definition",
                    ),
                    Choice::new(true, "On"),
                ]
            }),
        });
        let mut listed: Vec<&'static dyn AnySetting> = vec![on];
        let server = (servers.len() > 1).then(|| {
            let server = forever(Setting {
                key: leak(format!("languages.{}.server", group.id)),
                name: "Server",
                description: leak(format!(
                    "Which language server analyzes {} files",
                    group.name
                )),
                default: servers[0].id.clone(),
                control: Control::SelectList(
                    servers
                        .iter()
                        .map(|server| Choice::new(server.id.clone(), server.label.clone()))
                        .collect(),
                ),
            });
            listed.push(forever(ShownWhen {
                setting: server,
                when: Box::new(move |scope, cx| on.get_in(scope, cx)),
            }));
            server
        });
        Settings::declare(page, listed, cx);
        for provider in servers.iter().filter(|server| !server.options.is_empty()) {
            let card = page.card(leak(format!("{} settings", provider.label)));
            let mut listed: Vec<&'static dyn AnySetting> = Vec::new();
            for option in &provider.options {
                let setting = option_setting(provider, option);
                made.options.push(OptionSetting {
                    provider: provider.id.clone(),
                    key: option.key.clone(),
                    setting,
                });
                let chosen = provider.id.clone();
                listed.push(forever(ShownWhen {
                    setting,
                    when: Box::new(move |scope, cx| {
                        on.get_in(scope, cx)
                            && server.is_none_or(|server| server.get_in(scope, cx) == chosen)
                    }),
                }));
            }
            Settings::declare(card, listed, cx);
        }
        made.groups.push(GroupSettings {
            id: group.id.clone(),
            on,
            server,
        });
    }
    cx.set_global(made);
}

/// The setting for one of `provider`'s options: two to four choices side by side, or more in a
/// select.
fn option_setting(provider: &ServerProvider, option: &ServerOption) -> &'static Setting<String> {
    let choices: Vec<_> = option
        .choices
        .iter()
        .map(|(value, label)| Choice::new(value.clone(), label.clone()))
        .collect();
    forever(Setting {
        key: leak(format!("language_servers.{}.{}", provider.id, option.key)),
        name: leak(option.name.clone()),
        description: leak(option.description.clone()),
        default: option.default_value().to_owned(),
        control: match choices.len() {
            2..=4 => Control::SegmentedList(choices),
            _ => Control::SelectList(choices),
        },
    })
}

impl LanguageSettings {
    /// The servers and options chosen in `scope`.
    fn choices(&self, scope: Scope, cx: &App) -> ServerChoices {
        let mut servers = HashMap::new();
        for group in &self.groups {
            if !group.on.get_in(scope, cx) {
                servers.insert(group.id.clone(), None);
            } else if let Some(server) = group.server {
                servers.insert(group.id.clone(), Some(server.get_in(scope, cx)));
            }
        }
        let mut options: HashMap<String, model::ServerOptions> = HashMap::new();
        for option in &self.options {
            options
                .entry(option.provider.clone())
                .or_default()
                .insert(option.key.clone(), option.setting.get_in(scope, cx));
        }
        ServerChoices { servers, options }
    }
}

/// Chooses each open project's servers and their options from its settings, from now on.
pub fn follow_language_servers(projects: Entity<Projects>, cx: &mut App) {
    apply(&projects, cx);
    let following = projects.clone();
    cx.observe_global::<Settings>(move |cx| apply(&following, cx))
        .detach();
    // A project opened since has no choices yet.
    cx.observe(&projects, |projects, cx| apply(&projects, cx))
        .detach();
}

/// Chooses each open project's servers and their options from its settings now, as
/// [`follow_language_servers`] does whenever they change. Call it where servers might start
/// before that hears of settings just loaded.
pub fn apply(projects: &Entity<Projects>, cx: &mut App) {
    let Some(made) = cx.try_global::<LanguageSettings>() else {
        return;
    };
    let chosen: Vec<_> = projects
        .read(cx)
        .projects
        .iter()
        .map(|project| (project.id, made.choices(Scope::Project(project.id.0), cx)))
        .collect();
    projects.update(cx, |projects, cx| projects.set_server_choices(chosen, cx));
}

/// `text` for as long as the app runs, which a setting made at runtime names itself with.
fn leak(text: String) -> &'static str {
    Box::leak(text.into_boxed_str())
}

/// `setting` for as long as the app runs, which [`Settings::declare`] needs.
fn forever<T>(setting: T) -> &'static T {
    Box::leak(Box::new(setting))
}

/// What a project would read, for tests.
#[cfg(test)]
fn choices_in(scope: Scope, cx: &App) -> ServerChoices {
    cx.global::<LanguageSettings>().choices(scope, cx)
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;
    use model::{
        LanguageServerBackend,
        fixtures::{FAKE_JAVA_SERVERS, FakeLanguageServers},
    };
    use settings::Settings;

    use super::*;

    fn declared(cx: &mut TestAppContext) {
        cx.update(|cx| declare_settings(&FakeLanguageServers.providers(), cx));
    }

    /// The keys listed for `scope`, in order, on the page called `page`.
    fn listed(page: &str, scope: Scope, cx: &App) -> Vec<&'static str> {
        let outline = crate::settings::outline_for_tests(scope, cx);
        let languages = outline
            .iter()
            .find(|category| category.name == CATEGORY.name())
            .expect("Languages is listed");
        let page = languages
            .pages
            .iter()
            .find(|known| known.name == page)
            .expect("the page is listed");
        page.settings.iter().map(|setting| setting.key()).collect()
    }

    #[gpui::test]
    fn a_group_with_one_server_only_turns_it_on_and_off(cx: &mut TestAppContext) {
        declared(cx);
        cx.update(|cx| {
            assert_eq!(
                listed("Rust", Scope::Everywhere, cx),
                ["languages.rust.language_server"]
            );
            assert_eq!(choices_in(Scope::Everywhere, cx).servers.get("rust"), None);
            Settings::load("languages.rust.language_server = false\n", cx);
            assert_eq!(
                choices_in(Scope::Everywhere, cx).servers.get("rust"),
                Some(&None)
            );
        });
    }

    #[gpui::test]
    fn a_servers_options_show_while_its_chosen_and_on(cx: &mut TestAppContext) {
        declared(cx);
        let [jdtls, java_next] = FAKE_JAVA_SERVERS;
        let indexing = format!("language_servers.{java_next}.indexing");
        cx.update(|cx| {
            assert_eq!(
                listed("Java", Scope::Everywhere, cx),
                ["languages.java.language_server", "languages.java.server"]
            );
            let source = format!(
                "[languages.java]\nserver = '{java_next}'\n\n[language_servers.{java_next}]\nindexing = 'full'\n"
            );
            assert_eq!(Settings::load(&source, cx), Vec::<String>::new());
            assert_eq!(
                listed("Java", Scope::Everywhere, cx),
                [
                    "languages.java.language_server",
                    "languages.java.server",
                    indexing.as_str()
                ]
            );
            let choices = choices_in(Scope::Everywhere, cx);
            assert_eq!(
                choices.servers.get("java"),
                Some(&Some(java_next.to_owned()))
            );
            assert_eq!(choices.options[java_next]["indexing"], "full");

            let off = format!("[languages.java]\nserver = '{java_next}'\nlanguage_server = false\n");
            assert_eq!(Settings::load(&off, cx), Vec::<String>::new());
            assert_eq!(
                listed("Java", Scope::Everywhere, cx),
                ["languages.java.language_server"]
            );
            assert_eq!(
                choices_in(Scope::Everywhere, cx).servers.get("java"),
                Some(&None)
            );

            let unknown = Settings::load(&format!("languages.java.server = '{jdtls}x'\n"), cx);
            assert_eq!(unknown.len(), 1, "{unknown:?}");
        });
    }

    #[gpui::test]
    fn declaring_again_keeps_the_settings_made(cx: &mut TestAppContext) {
        declared(cx);
        declared(cx);
        let problems =
            cx.update(|cx| Settings::load("languages.rust.language_server = false\n", cx));
        assert_eq!(problems, Vec::<String>::new());
    }
}
