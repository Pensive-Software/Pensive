//! A folder setting's value: a folder icon and the path, which opens a dialog to pick another.

use gpui::{App, ElementId, SharedString, Window, div, prelude::*};
use theme::{ActiveTheme, IconSize, Typeset, dp};

use crate::{Callback, Icon, IconName, OnClick, callback, menu::MIN_WIDTH};

#[derive(IntoElement)]
pub struct FolderField {
    id: ElementId,
    folder: SharedString,
    on_click: Option<Callback<()>>,
}

impl FolderField {
    /// `folder` is the path, or what the setting falls back to when none is picked.
    pub fn new(id: impl Into<ElementId>, folder: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            folder: folder.into(),
            on_click: None,
        }
    }

    /// Called on a click, to ask for a folder.
    pub fn on_click(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(callback(handler));
        self
    }
}

impl RenderOnce for FolderField {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let colors = &cx.theme().colors;
        let density = cx.density();
        div()
            .id(self.id)
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .min_w(MIN_WIDTH)
            .max_w(dp(320.))
            .h(density.row_height)
            .pl_2()
            .pr_2p5()
            .rounded(density.radius_md)
            .border_1()
            .border_color(colors.border)
            .bg(colors.surface_raised)
            .hover(|field| field.bg(colors.surface_selected))
            .text_color(colors.text)
            .typeset(density.body)
            .child(
                Icon::new(IconName::Folder)
                    .size(IconSize::Medium)
                    .color(colors.text_faint),
            )
            .child(div().min_w_0().truncate().child(self.folder))
            .on_click_callback(self.on_click)
    }
}

#[cfg(feature = "mocks")]
pub(crate) fn mocks() -> Vec<mock::Mock> {
    vec![
        mock::Mock::component("folder_field", "gallery", || {
            crate::Gallery::new("Folder field")
                .section(
                    "Folders",
                    [
                        ("Default", r"C:\Users\sam\AppData\Local\Pensive"),
                        ("Picked", "/home/sam/.cache/pensive"),
                        (
                            "Long",
                            "/Volumes/Projects/clients/northwind/tooling/caches/pensive",
                        ),
                    ]
                    .map(|(label, folder)| {
                        (label, FolderField::new(label, folder).into_any_element())
                    }),
                )
                .into_any_element()
        })
        .size(640., 300.),
    ]
}

#[cfg(test)]
#[expect(clippy::disallowed_methods, reason = "tests click at window pixels")]
mod tests {
    use std::{cell::Cell, rc::Rc};

    use gpui::{Context, Modifiers, TestAppContext, point, px};

    use super::*;

    struct Field {
        clicks: Rc<Cell<usize>>,
    }

    impl Render for Field {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let clicks = self.clicks.clone();
            div().size_full().child(
                FolderField::new("cache", "/home/sam/.cache/pensive")
                    .on_click(move |_, _| clicks.set(clicks.get() + 1)),
            )
        }
    }

    #[gpui::test]
    fn clicking_asks_for_a_folder(cx: &mut TestAppContext) {
        cx.update(theme::init);
        let clicks = Rc::new(Cell::new(0));
        let (_, cx) = cx.add_window_view(|_, _| Field {
            clicks: clicks.clone(),
        });
        cx.simulate_click(point(px(20.), px(10.)), Modifiers::none());
        assert_eq!(clicks.get(), 1);
    }
}
