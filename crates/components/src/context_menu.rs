//! A menu of actions on something right-clicked, each with an icon, at the pointer and above every
//! pane. It closes on a click outside it.

use std::rc::Rc;

use gpui::{App, FocusHandle, Pixels, Point, SharedString, Window, anchored, deferred, prelude::*};

use crate::{
    Callback, IconName, callback,
    menu::{Leading, menu_row, menu_surface},
};

#[derive(IntoElement)]
pub struct ContextMenu {
    items: Vec<(IconName, SharedString)>,
    position: Option<Point<Pixels>>,
    focus: Option<FocusHandle>,
    hovered: Option<usize>,
    on_pick: Option<Callback<usize>>,
    on_dismiss: Option<Callback<()>>,
}

impl ContextMenu {
    pub fn new(items: impl IntoIterator<Item = (IconName, impl Into<SharedString>)>) -> Self {
        Self {
            items: items
                .into_iter()
                .map(|(icon, label)| (icon, label.into()))
                .collect(),
            position: None,
            focus: None,
            hovered: None,
            on_pick: None,
            on_dismiss: None,
        }
    }

    /// Where it opens, in the window, such as where the pointer was. Without one it sits in place,
    /// as in a gallery.
    pub fn position(mut self, position: Point<Pixels>) -> Self {
        self.position = Some(position);
        self
    }

    /// The focus it takes while it's open, so its owner's key bindings reach it first.
    pub fn focus(mut self, focus: &FocusHandle) -> Self {
        self.focus = Some(focus.clone());
        self
    }

    /// Fills the item at `hovered` as if the pointer were on it, for a mock.
    pub fn hovered(mut self, hovered: Option<usize>) -> Self {
        self.hovered = hovered;
        self
    }

    /// Called with the index of the item clicked.
    pub fn on_pick(mut self, handler: impl Fn(usize, &mut Window, &mut App) + 'static) -> Self {
        self.on_pick = Some(Rc::new(handler));
        self
    }

    /// Called on a click outside the menu.
    pub fn on_dismiss(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_dismiss = Some(callback(handler));
        self
    }
}

impl RenderOnce for ContextMenu {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let rows: Vec<_> = self
            .items
            .into_iter()
            .enumerate()
            .map(|(index, (icon, label))| {
                let on_pick = self.on_pick.clone();
                menu_row(index, Leading::Icon(icon), self.hovered == Some(index), cx)
                    .child(label)
                    .on_click(move |_, window, cx| {
                        cx.stop_propagation();
                        if let Some(handler) = &on_pick {
                            handler(index, window, cx)
                        }
                    })
                    .into_any_element()
            })
            .collect();
        let on_dismiss = self.on_dismiss;
        let surface = menu_surface(
            rows,
            move |window, cx| {
                if let Some(handler) = &on_dismiss {
                    handler((), window, cx)
                }
            },
            cx,
        )
        .when_some(self.focus, |surface, focus| surface.track_focus(&focus));
        match self.position {
            Some(position) => deferred(
                anchored()
                    .position(position)
                    .snap_to_window()
                    .child(surface),
            )
            .priority(2)
            .into_any_element(),
            None => surface.into_any_element(),
        }
    }
}

#[cfg(feature = "mocks")]
pub(crate) fn mocks() -> Vec<mock::Mock> {
    use gpui::div;
    use theme::dp;

    vec![
        mock::Mock::component("context_menu", "gallery", || {
            crate::Gallery::new("ContextMenu")
                .section(
                    "States",
                    [("Resting", None), ("New file hovered", Some(0))].map(|(name, hovered)| {
                        let items = [(IconName::File, "New file"), (IconName::Copy, "Copy path")];
                        let menu = ContextMenu::new(items).hovered(hovered);
                        (name, div().w(dp(200.)).child(menu).into_any_element())
                    }),
                )
                .into_any_element()
        })
        .size(560., 260.),
    ]
}
