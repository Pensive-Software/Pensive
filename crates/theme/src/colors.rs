//! The color roles components read: the interface's, and the code's in `SyntaxColors`.

use gpui::Hsla;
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

    /// Added lines and words, file status A, success.
    pub diff_added: Hsla,
    /// Removed lines and words, file status D, conflicts and destructive actions.
    pub diff_removed: Hsla,
    /// File status M, moved lines and warnings.
    pub diff_modified: Hsla,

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
    pub function: Hsla,
    pub call: Hsla,
    pub parameter: Hsla,
    pub property: Hsla,
    pub constant: Hsla,
    pub annotation: Hsla,
    pub operator: Hsla,
    pub tag: Hsla,
    pub tag_attribute: Hsla,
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
        vec![
            role("Surfaces", "surface_app", self.surface_app),
            role("Surfaces", "surface_panel", self.surface_panel),
            role("Surfaces", "surface_raised", self.surface_raised),
            role("Surfaces", "surface_selected", self.surface_selected),
            role("Surfaces", "shadow", self.shadow),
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
            role("Diff", "diff_added", self.diff_added),
            role("Diff", "diff_removed", self.diff_removed),
            role("Diff", "diff_modified", self.diff_modified),
            role("Syntax", "syntax_keyword", self.syntax.keyword),
            role("Syntax", "syntax_string", self.syntax.string),
            role("Syntax", "syntax_number", self.syntax.number),
            role("Syntax", "syntax_comment", self.syntax.comment),
            role("Syntax", "syntax_type", self.syntax.r#type),
            role("Syntax", "syntax_function", self.syntax.function),
            role("Syntax", "syntax_call", self.syntax.call),
            role("Syntax", "syntax_parameter", self.syntax.parameter),
            role("Syntax", "syntax_property", self.syntax.property),
            role("Syntax", "syntax_constant", self.syntax.constant),
            role("Syntax", "syntax_annotation", self.syntax.annotation),
            role("Syntax", "syntax_operator", self.syntax.operator),
            role("Syntax", "syntax_tag", self.syntax.tag),
            role("Syntax", "syntax_tag_attribute", self.syntax.tag_attribute),
            role("Accent", "accent_subtle", self.accent_subtle),
            role("Accent", "accent_border", self.accent_border),
            role("Accent", "accent_solid", self.accent_solid),
            role("Accent", "accent_solid_hover", self.accent_solid_hover),
            role("Accent", "accent_label", self.accent_label),
            role("Accent", "accent_fg", self.accent_fg),
        ]
    }
}

#[cfg(test)]
mod tests {
    use gpui::Rgba;

    use super::*;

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
                ("syntax_keyword", colors.syntax.keyword),
                ("syntax_string", colors.syntax.string),
                ("syntax_number", colors.syntax.number),
                ("syntax_comment", colors.syntax.comment),
                ("syntax_type", colors.syntax.r#type),
                ("syntax_function", colors.syntax.function),
                ("syntax_call", colors.syntax.call),
                ("syntax_parameter", colors.syntax.parameter),
                ("syntax_property", colors.syntax.property),
                ("syntax_constant", colors.syntax.constant),
                ("syntax_annotation", colors.syntax.annotation),
                ("syntax_operator", colors.syntax.operator),
                ("syntax_tag", colors.syntax.tag),
                ("syntax_tag_attribute", colors.syntax.tag_attribute),
            ];
            let surfaces = [
                ("surface_app", colors.surface_app),
                ("surface_panel", colors.surface_panel),
            ];
            for (text_name, text) in text {
                for (surface_name, surface) in surfaces {
                    let ratio = contrast(text, surface);
                    assert!(
                        ratio >= 4.5,
                        "{text_name} on {surface_name} is {ratio:.2}:1 in {}",
                        built_in.name
                    );
                }
            }
        }
    }
}
