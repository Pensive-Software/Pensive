//! The control that changes a declared setting, built from what it shows now.

use components::{IconName, ScrollToChange, SegmentedControl, Select, Stepper, Toggle};
use gpui::{AnyElement, App, IntoElement};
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
