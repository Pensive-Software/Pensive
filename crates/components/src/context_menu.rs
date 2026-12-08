//! A menu of actions on something right-clicked, each with an icon, at the pointer and above every
//! pane. It asks to close on a click outside it or on an item.

use std::rc::Rc;

use gpui::{App, Pixels, Point, SharedString, Window, anchored, deferred, prelude::*};

use crate::{
    Callback, IconName, callback,
    menu::{Leading, Opened, menu_row, menu_surface, pick},
};

#[derive(IntoElement)]
pub struct ContextMenu {
    items: Vec<(IconName, SharedString)>,
    position: Option<Point<Pixels>>,
    opened: Opened,
    on_pick: Option<Callback<usize>>,
    on_close: Option<Callback<()>>,
}

impl ContextMenu {
    pub fn new(items: impl IntoIterator<Item = (IconName, impl Into<SharedString>)>) -> Self {
        Self {
            items: items
                .into_iter()
                .map(|(icon, label)| (icon, label.into()))
                .collect(),
            position: None,
            opened: Opened::default(),
            on_pick: None,
            on_close: None,
        }
    }

    /// Where it opens, in the window, such as where the pointer was. Without one it sits in place,
    /// as in a gallery.
    pub fn position(mut self, position: Point<Pixels>) -> Self {
        self.position = Some(position);
        self
    }

    /// The focus it holds and the item it fills, which its owner keeps.
    pub fn opened(mut self, opened: Opened) -> Self {
        self.opened = opened;
        self
    }

    /// Called with the index of the item clicked.
    pub fn on_pick(mut self, handler: impl Fn(usize, &mut Window, &mut App) + 'static) -> Self {
        self.on_pick = Some(Rc::new(handler));
        self
    }

    /// Called to close it: on a click outside it, and after an item is picked.
    pub fn on_close(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_close = Some(callback(handler));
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
                let highlighted = self.opened.highlighted == Some(index);
                menu_row(index, Leading::Icon(icon), highlighted, cx)
                    .child(label)
                    .on_click(pick(index, &self.on_pick, &self.on_close))
                    .into_any_element()
            })
            .collect();
        let surface = menu_surface(rows, self.opened.focus, self.on_close, cx);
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
                        let menu = ContextMenu::new(items).opened(Opened::highlighting(hovered));
                        (name, div().w(dp(200.)).child(menu).into_any_element())
                    }),
                )
                .into_any_element()
        })
        .size(560., 260.),
    ]
}
