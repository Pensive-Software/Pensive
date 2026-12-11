//! The color roles components read: the interface's, and the code's in `SyntaxColors`.

use gpui::{Hsla, Rgba};
use refineable::Refineable;
use serde::{Deserialize, Serialize};

/// Picks one role out of the theme, such as `|colors| colors.diff_added`, for a component that
/// reads it when it renders.
pub type ColorRole = fn(&ThemeColors) -> Hsla;

#[derive(Refineable, Clone, Debug, Deserialize)]
#[refineable(Debug, Serialize, Deserialize)]
pub struct ThemeColors {
    /// Window background and diff body.
    pub surface_app: Hsla,
    /// Sidebar, headers and status bar.
    pub surface_panel: Hsla,
    /// Menus, inputs and row hover.
    pub surface_raised: Hsla,
    /// The selected file or commit.
    pub surface_selected: Hsla,
    /// The drop shadow under floating surfaces. Each `Shadow` size scales its alpha.
    pub shadow: Hsla,
    /// The shadow around the window, where Tarkka draws the window's frame.
    pub window_shadow: Hsla,
    /// What dims the window behind the command palette. The Scrim setting sets how much.
    pub scrim: Hsla,
    /// Selected text in the editor and in text fields.
    pub selection: Hsla,

    /// Dividers inside a panel.
    pub border_subtle: Hsla,
    /// Panel edges and inputs.
    pub border: Hsla,
    /// The keyboard focus ring.
    pub border_focus: Hsla,

    /// Titles and the selected row's label.
    pub text_strong: Hsla,
    /// Body text and code.
    pub text: Hsla,
    /// Secondary labels.
    pub text_muted: Hsla,
    /// SHAs, hunk headers and hints.
    pub text_faint: Hsla,
    /// Disabled text only. Below the 4.5:1 contrast minimum, which disabled text is exempt from.
    pub text_disabled: Hsla,
    /// Line numbers of unchanged lines. Below 4.5:1 on purpose, so the colored numbers of changed
    /// lines stand out.
    pub diff_line_number: Hsla,

    /// The default action's fill. Its label uses `surface_app`.
    pub button_primary: Hsla,
    /// Every other button's fill. Its label uses `text`.
    pub button_secondary: Hsla,
    /// The outline a switch keeps on and off, between `border` and `text_disabled`.
    pub control_outline: Hsla,
    /// The edges of a success toast or tooltip, drawn over its fill.
    pub success_outline: Hsla,
    /// The edges of a warning toast or tooltip.
    pub warning_outline: Hsla,
    /// The edges of an error toast or tooltip.
    pub error_outline: Hsla,

    /// Added lines and words, file status A, success.
    pub diff_added: Hsla,
    /// Removed lines and words, file status D, conflicts and destructive actions.
    pub diff_removed: Hsla,
    /// File status M, moved lines and warnings.
    pub diff_modified: Hsla,
    /// The fill behind an added line.
    pub diff_added_line: Hsla,
    /// The fill behind a removed line.
    pub diff_removed_line: Hsla,
    /// The fill behind the words that changed in an added line.
    pub diff_added_word: Hsla,
    /// The fill behind the words that changed in a removed line.
    pub diff_removed_word: Hsla,
    /// The fold between changes, which hides the unchanged lines.
    pub fold_fill: Hsla,
    /// The label over each side of a conflict.
    pub conflict_fill: Hsla,

    #[refineable]
    pub syntax: SyntaxColors,

    /// Info callout fill.
    pub accent_subtle: Hsla,
    /// Info callout edge.
    pub accent_border: Hsla,
    /// The accent button's fill.
    pub accent_solid: Hsla,
    /// The accent button when hovered or pressed.
    pub accent_solid_hover: Hsla,
    /// The accent button's label.
    pub accent_label: Hsla,
    /// The accent button's shortcut hint, beside its label.
    pub accent_hint: Hsla,
    /// The tinted button's fill.
    pub accent_tint: Hsla,
    /// The tinted button when hovered or pressed.
    pub accent_tint_hover: Hsla,
    /// Links and the info icon.
    pub accent_fg: Hsla,
}

/// Code foregrounds, tuned to remain legible over both diff fills.
#[derive(Refineable, Clone, Debug, Deserialize)]
#[refineable(Debug, Serialize, Deserialize)]
pub struct SyntaxColors {
    pub keyword: Hsla,
    pub string: Hsla,
    pub number: Hsla,
    pub comment: Hsla,
    pub r#type: Hsla,
    pub abstract_class: Hsla,
    pub interface: Hsla,
    pub r#enum: Hsla,
    pub type_parameter: Hsla,
    pub function: Hsla,
    pub method: Hsla,
    /// Also a Rust associated function without `self`.
    pub static_method: Hsla,
    /// Also a Java interface method without a body.
    pub abstract_method: Hsla,
    pub call: Hsla,
    pub method_call: Hsla,
    /// Local variables. Plain text in the built-in themes.
    pub variable: Hsla,
    pub parameter: Hsla,
    /// A variable a closure or inner function uses from around it.
    pub captured_variable: Hsla,
    pub property: Hsla,
    pub constant: Hsla,
    pub annotation: Hsla,
    pub operator: Hsla,
    pub tag: Hsla,
    pub tag_attribute: Hsla,
    pub tag_value: Hsla,
}

/// A role's name and color, for showing every role at once.
pub struct Role {
    pub group: &'static str,
    pub name: &'static str,
    pub color: Hsla,
}

impl ThemeColors {
    /// Every role in field order, with the group the theme gallery lists it under.
    pub fn roles(&self) -> Vec<Role> {
        let role = |group, name, color| Role { group, name, color };
        let mut roles = vec![
            role("Surfaces", "surface_app", self.surface_app),
            role("Surfaces", "surface_panel", self.surface_panel),
            role("Surfaces", "surface_raised", self.surface_raised),
            role("Surfaces", "surface_selected", self.surface_selected),
            role("Surfaces", "shadow", self.shadow),
            role("Surfaces", "window_shadow", self.window_shadow),
            role("Surfaces", "scrim", self.scrim),
            role("Surfaces", "selection", self.selection),
            role("Borders", "border_subtle", self.border_subtle),
            role("Borders", "border", self.border),
            role("Borders", "border_focus", self.border_focus),
            role("Text", "text_strong", self.text_strong),
            role("Text", "text", self.text),
            role("Text", "text_muted", self.text_muted),
            role("Text", "text_faint", self.text_faint),
            role("Text", "text_disabled", self.text_disabled),
            role("Text", "diff_line_number", self.diff_line_number),
            role("Controls", "button_primary", self.button_primary),
            role("Controls", "button_secondary", self.button_secondary),
            role("Controls", "control_outline", self.control_outline),
            role("Controls", "success_outline", self.success_outline),
            role("Controls", "warning_outline", self.warning_outline),
            role("Controls", "error_outline", self.error_outline),
            role("Diff", "diff_added", self.diff_added),
            role("Diff", "diff_removed", self.diff_removed),
            role("Diff", "diff_modified", self.diff_modified),
            role("Diff", "diff_added_line", self.diff_added_line),
            role("Diff", "diff_removed_line", self.diff_removed_line),
            role("Diff", "diff_added_word", self.diff_added_word),
            role("Diff", "diff_removed_word", self.diff_removed_word),
            role("Diff", "fold_fill", self.fold_fill),
            role("Diff", "conflict_fill", self.conflict_fill),
        ];
        roles.extend(self.syntax.roles());
        roles.extend([
            role("Accent", "accent_subtle", self.accent_subtle),
            role("Accent", "accent_border", self.accent_border),
            role("Accent", "accent_solid", self.accent_solid),
            role("Accent", "accent_solid_hover", self.accent_solid_hover),
            role("Accent", "accent_label", self.accent_label),
            role("Accent", "accent_hint", self.accent_hint),
            role("Accent", "accent_tint", self.accent_tint),
            role("Accent", "accent_tint_hover", self.accent_tint_hover),
            role("Accent", "accent_fg", self.accent_fg),
        ]);
        roles
    }

    /// Whether the window is lighter than middle gray, so text on it is dark.
    #[expect(
        clippy::disallowed_methods,
        reason = "black and white are what lightness is measured against"
    )]
    pub(crate) fn is_light(&self) -> bool {
        contrast(self.surface_app, gpui::black()) > contrast(self.surface_app, gpui::white())
    }
}

impl SyntaxColors {
    /// Every role in field order, listed under Syntax.
    pub fn roles(&self) -> Vec<Role> {
        let role = |name, color| Role {
            group: "Syntax",
            name,
            color,
        };
        vec![
            role("keyword", self.keyword),
            role("string", self.string),
            role("number", self.number),
            role("comment", self.comment),
            role("type", self.r#type),
            role("abstract_class", self.abstract_class),
            role("interface", self.interface),
            role("enum", self.r#enum),
            role("type_parameter", self.type_parameter),
            role("function", self.function),
            role("method", self.method),
            role("static_method", self.static_method),
            role("abstract_method", self.abstract_method),
            role("call", self.call),
            role("method_call", self.method_call),
            role("variable", self.variable),
            role("parameter", self.parameter),
            role("captured_variable", self.captured_variable),
            role("property", self.property),
            role("constant", self.constant),
            role("annotation", self.annotation),
            role("operator", self.operator),
            role("tag", self.tag),
            role("tag_attribute", self.tag_attribute),
            role("tag_value", self.tag_value),
        ]
    }

    /// Whether every role reaches the contrast minimum on the surfaces code sits on in `colors`.
    pub(crate) fn reads_on(&self, colors: &ThemeColors) -> bool {
        self.roles().iter().all(|role| {
            [colors.surface_app, colors.surface_panel]
                .into_iter()
                .all(|surface| contrast(role.color, surface) >= MINIMUM_CONTRAST)
        })
    }
}

/// `color` at `opacity` of its own alpha, for a strength a setting decides or `0.` for the clear end
/// of a fade. Any other color worked out from a role belongs in a theme file, as a role of its own.
#[expect(
    clippy::disallowed_methods,
    reason = "this is the one way around the rule, for strengths themes don't decide"
)]
pub fn faded(color: Hsla, opacity: f32) -> Hsla {
    color.opacity(opacity)
}

/// The WCAG contrast ratio body text needs.
const MINIMUM_CONTRAST: f32 = 4.5;

/// WCAG's contrast ratio, from 1 (none) to 21 (black on white).
fn contrast(a: Hsla, b: Hsla) -> f32 {
    let luminance = |color: Hsla| {
        let Rgba { r, g, b, .. } = color.into();
        let linear = |channel: f32| {
            if channel <= 0.03928 {
                channel / 12.92
            } else {
                ((channel + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * linear(r) + 0.7152 * linear(g) + 0.0722 * linear(b)
    };
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_meets_the_contrast_minimum_on_every_surface_it_sits_on() {
        for built_in in &crate::BUILT_IN {
            let colors = built_in.theme().colors;
            let text = [
                ("text", colors.text),
                ("text_muted", colors.text_muted),
                ("text_faint", colors.text_faint),
                ("diff_added", colors.diff_added),
                ("diff_removed", colors.diff_removed),
                ("diff_modified", colors.diff_modified),
                ("accent_fg", colors.accent_fg),
            ]
            .into_iter()
            .chain(
                colors
                    .syntax
                    .roles()
                    .into_iter()
                    .map(|role| (role.name, role.color)),
            );
            let surfaces = [
                ("surface_app", colors.surface_app),
                ("surface_panel", colors.surface_panel),
            ];
            for (text_name, text) in text {
                for (surface_name, surface) in surfaces {
                    let ratio = contrast(text, surface);
                    assert!(
                        ratio >= MINIMUM_CONTRAST,
                        "{text_name} on {surface_name} is {ratio:.2}:1 in {}",
                        built_in.name
                    );
                }
            }
        }
    }
}
