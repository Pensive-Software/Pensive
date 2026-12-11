//! A menu of actions under the control that opens it, where one that can't run right now is
//! grayed out with the reason under it.

use gpui::{App, ElementId, SharedString, Window, div, prelude::*};
use theme::{ActiveTheme, IconSize, Typeset};

use crate::{
    Callback, IconName, Opened, callback,
    menu::{Leading, menu, menu_row, pick},
};

/// One action in an [`ActionMenu`].
pub struct MenuAction {
    icon: IconName,
    label: SharedString,
    unavailable: Option<SharedString>,
}

impl MenuAction {
    pub fn new(icon: IconName, label: impl Into<SharedString>) -> Self {
        Self {
            icon,
            label: label.into(),
            unavailable: None,
        }
    }

    /// Grays the action out and ignores clicks on it, with `why` under it.
    pub fn unavailable(mut self, why: Option<impl Into<SharedString>>) -> Self {
        self.unavailable = why.map(Into::into);
        self
    }
}

/// The menu, which opens under its parent's left edge. The parent must be `relative`.
#[derive(IntoElement)]
pub struct ActionMenu {
    id: ElementId,
    actions: Vec<MenuAction>,
    opened: Opened,
    on_pick: Option<Callback<usize>>,
    on_close: Option<Callback<()>>,
}

impl ActionMenu {
    pub fn new(id: impl Into<ElementId>, actions: impl IntoIterator<Item = MenuAction>) -> Self {
        Self {
            id: id.into(),
            actions: actions.into_iter().collect(),
            opened: Opened::default(),
            on_pick: None,
            on_close: None,
        }
    }

    /// The focus it holds while open, and the row filled as if the pointer were on it.
    pub fn opened(mut self, opened: Opened) -> Self {
        self.opened = opened;
        self
    }

    /// Called with the index of the action clicked, before `on_close`.
    pub fn on_pick(mut self, handler: impl Fn(usize, &mut Window, &mut App) + 'static) -> Self {
        self.on_pick = Some(std::rc::Rc::new(handler));
        self
    }

    /// Called on a click outside the menu, and after a pick.
    pub fn on_close(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_close = Some(callback(handler));
        self
    }
}

impl RenderOnce for ActionMenu {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let colors = &cx.theme().colors;
        let density = cx.density();
        let rows: Vec<_> = self
            .actions
            .into_iter()
            .enumerate()
            .map(|(index, action)| {
                let id = crate::child_id(&self.id, format!("action-{index}"));
                let Some(why) = action.unavailable else {
                    let highlighted = self.opened.highlighted == Some(index);
                    return menu_row(id, Leading::Icon(action.icon), highlighted, cx)
                        .child(action.label)
                        .on_click(pick(index, &self.on_pick, &self.on_close))
                        .into_any_element();
                };
                let row = div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .h(density.row_height)
                    .px_2()
                    .whitespace_nowrap()
                    .text_color(colors.text_disabled)
                    .child(
                        crate::Icon::new(action.icon)
                            .size(IconSize::Medium)
                            .color(colors.text_disabled),
                    )
                    .child(action.label);
                // Under the label, past the icon and the gap after it.
                let why = div()
                    .pl(density.icon(IconSize::Medium) + theme::dp(16.))
                    .pr_2()
                    .pb_1p5()
                    .mt_neg_1()
                    .typeset(density.small)
                    .text_color(colors.text_faint)
                    .child(why);
                div().id(id).child(row).child(why).into_any_element()
            })
            .collect();
        menu(rows, self.opened.focus, self.on_close, cx)
    }
}

#[cfg(feature = "mocks")]
pub(crate) fn mocks() -> Vec<mock::Mock> {
    use theme::dp;

    fn pull(clean: bool, highlighted: Option<usize>) -> gpui::AnyElement {
        let why = (!clean).then_some("Commit or stash your changes first");
        let actions = [
            MenuAction::new(IconName::GitMerge, "Merge 2 commits from origin in"),
            MenuAction::new(
                IconName::GitCommitHorizontal,
                "Rebase 3 commits onto origin",
            )
            .unavailable(why),
        ];
        let menu = ActionMenu::new("pull", actions).opened(Opened::highlighting(highlighted));
        // Room for the menu, which hangs under its control.
        div()
            .relative()
            .w(dp(260.))
            .h(dp(110.))
            .child(div().relative().h(dp(4.)).child(menu))
            .into_any_element()
    }

    vec![
        mock::Mock::component("action_menu", "gallery", || {
            crate::Gallery::new("ActionMenu")
                .section(
                    "States",
                    [
                        ("Resting", pull(true, None)),
                        ("The first action hovered", pull(true, Some(0))),
                        ("One that can't run now", pull(false, None)),
                    ],
                )
                .into_any_element()
        })
        .size(960., 320.),
    ]
}
