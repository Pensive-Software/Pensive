//! The control that changes a declared setting, built from what it shows now.

use components::{
    FolderField, IconName, ScrollToChange, SegmentedControl, Select, Stepper, Toggle,
};
use gpui::{AnyElement, App, IntoElement, PathPromptOptions};
use model::{Notice, Notices, Origin};
use settings::{AnySetting, ControlState, Scope, Settings};
use strum::VariantArray;

/// The control for `setting`, whose `state` was read in `shown`. Using it changes the setting in
/// `scope`, and so does the wheel once the pointer rests on a control with ordered values.
pub(crate) fn setting_control(
    setting: &'static dyn AnySetting,
    state: &ControlState,
    shown: Scope,
    scope: Scope,
) -> AnyElement {
    let edit = move |cx: &mut App, change: &dyn Fn(&mut App)| {
        shown.while_reading(cx, |cx| Settings::edit_in(scope, cx, change))
    };
    let id = setting.key();
    let control = match state {
        ControlState::Toggle(on) => {
            return Toggle::new(id, *on)
                .on_change(move |_, _, cx| edit(cx, &|cx| setting.step(1, cx)))
                .into_any_element();
        }
        ControlState::Folder { label } => {
            return FolderField::new(id, label.clone())
                .on_click(move |_, cx| pick_folder(setting, shown, scope, cx))
                .into_any_element();
        }
        ControlState::Segmented { labels, selected } => {
            SegmentedControl::new(id, labels.clone(), *selected)
                .on_select(move |index, _, cx| edit(cx, &|cx| setting.choose(index, cx)))
                .into_any_element()
        }
        ControlState::Select {
            label,
            options,
            selected,
            sections,
            actions,
        } => Select::new(id, label.clone())
            .options(options.clone(), *selected)
            .sections(sections.clone())
            .actions(
                actions
                    .iter()
                    .filter_map(|(icon, label)| Some((icon_named(icon)?, label.clone())))
                    .collect(),
            )
            .on_choose(move |index, _, cx| edit(cx, &|cx| setting.choose(index, cx)))
            .on_action(move |index, _, cx| edit(cx, &|cx| setting.run_action(index, cx)))
            .into_any_element(),
        ControlState::Stepper {
            label,
            can_decrease,
            can_increase,
        } => Stepper::new(id, label.clone())
            .limits(*can_decrease, *can_increase)
            .on_step(move |step, _, cx| edit(cx, &|cx| setting.step_clamped(step, cx)))
            .into_any_element(),
    };
    ScrollToChange::new(id, control)
        .on_step(move |step, _, cx| edit(cx, &|cx| setting.step_clamped(step, cx)))
        .into_any_element()
}

/// The icon whose file is called `name`, such as `copy`.
fn icon_named(name: &str) -> Option<IconName> {
    IconName::VARIANTS
        .iter()
        .copied()
        .find(|icon| <&str>::from(*icon) == name)
}

/// Asks for a folder with the system's dialog, then sets `setting` to it in `scope`, as read in
/// `shown`. Closing the dialog leaves the setting as it was.
pub(crate) fn pick_folder(
    setting: &'static dyn AnySetting,
    shown: Scope,
    scope: Scope,
    cx: &mut App,
) {
    let picked = cx.prompt_for_paths(PathPromptOptions {
        files: false,
        directories: true,
        multiple: false,
        prompt: Some("Choose".into()),
    });
    cx.spawn(async move |cx| {
        let folder = match picked.await {
            Ok(Ok(paths)) => paths.and_then(|paths| paths.into_iter().next()),
            Ok(Err(error)) => {
                let notice = Notice::failed("Couldn't ask for a folder", Origin::Ui, &error);
                cx.update(|cx| Notices::post(notice, cx));
                None
            }
            // The dialog went away without an answer.
            Err(_) => None,
        };
        if let Some(folder) = folder {
            cx.update(|cx| {
                shown.while_reading(cx, |cx| {
                    Settings::edit_in(scope, cx, |cx| setting.pick_folder(folder, cx))
                })
            });
        }
    })
    .detach();
}

#[cfg(test)]
#[expect(clippy::disallowed_methods, reason = "tests click at window pixels")]
mod tests {
    use std::path::PathBuf;

    use gpui::{Context, Modifiers, Render, TestAppContext, Window, div, point, prelude::*, px};
    use settings::{Control, Setting};

    use super::*;

    static CACHE: Setting<Option<PathBuf>> = Setting {
        key: "cache",
        name: "Cache",
        description: "",
        default: None,
        control: Control::Folder {
            pick: Some,
            unset: |_| "The user's cache".into(),
        },
    };

    struct Row;

    impl Render for Row {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div().size_full().child(setting_control(
                &CACHE,
                &CACHE.state(cx),
                Scope::Everywhere,
                Scope::Everywhere,
            ))
        }
    }

    #[gpui::test]
    fn clicking_a_folder_asks_for_one_and_sets_the_one_picked(cx: &mut TestAppContext) {
        cx.update(theme::init);
        let (_, cx) = cx.add_window_view(|_, _| Row);
        cx.simulate_click(point(px(20.), px(10.)), Modifiers::none());
        assert!(cx.did_prompt_for_paths());
        let folder = PathBuf::from("/caches/pensive");
        cx.simulate_path_prompt_response({
            let folder = folder.clone();
            move |_| Some(vec![folder])
        });
        cx.run_until_parked();
        assert_eq!(cx.update(|window, cx| CACHE.get(window, cx)), Some(folder));
    }
}
