//! Shortcut labels read from the keymap, such as "Ctrl Shift C", so a label can't name keys that
//! aren't bound, or the wrong modifier on macOS.

use gpui::{Action, App, Keymap, Keystroke, SharedString};

/// The keys bound to `action`, or none when nothing binds it.
pub(crate) fn shortcut(action: &dyn Action, cx: &App) -> Option<SharedString> {
    shortcut_in(&cx.key_bindings().borrow(), action)
}

/// [`shortcut`] in `keymap`. The binding added last wins, since GPUI tries it first.
pub(crate) fn shortcut_in(keymap: &Keymap, action: &dyn Action) -> Option<SharedString> {
    let binding = keymap.bindings_for_action(action).last()?;
    let keys: Vec<String> = binding
        .keystrokes()
        .iter()
        .map(|keystroke| label(keystroke.inner()))
        .collect();
    Some(keys.join(", ").into())
}

/// The modifiers in the order macOS and Windows menus list them, then the key.
fn label(keystroke: &Keystroke) -> String {
    let modifiers = keystroke.modifiers;
    let mac = cfg!(target_os = "macos");
    let mut parts = Vec::new();
    if modifiers.control {
        parts.push("Ctrl");
    }
    if modifiers.alt {
        parts.push(if mac { "Option" } else { "Alt" });
    }
    if modifiers.shift {
        parts.push("Shift");
    }
    if modifiers.platform {
        parts.push(if mac { "Cmd" } else { "Super" });
    }
    if modifiers.function {
        parts.push("Fn");
    }
    let key = key_name(&keystroke.key);
    parts.push(&key);
    parts.join(" ")
}

fn key_name(key: &str) -> String {
    match key {
        "escape" => "Esc".into(),
        "delete" => "Del".into(),
        "up" => "↑".into(),
        "down" => "↓".into(),
        "left" => "←".into(),
        "right" => "→".into(),
        "pageup" => "Page Up".into(),
        "pagedown" => "Page Down".into(),
        _ => {
            let mut chars = key.chars();
            chars.next().map_or_else(String::new, |first| {
                first.to_uppercase().chain(chars).collect()
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use gpui::{KeyBinding, actions};

    use super::*;

    actions!(test, [Copy, Commit, Unbound]);

    #[test]
    fn a_label_names_each_modifier_then_the_key() {
        let keymap = Keymap::new(vec![
            KeyBinding::new("ctrl-shift-c", Copy, None),
            KeyBinding::new("ctrl-enter", Commit, None),
        ]);
        assert_eq!(shortcut_in(&keymap, &Copy).as_deref(), Some("Ctrl Shift C"));
        assert_eq!(shortcut_in(&keymap, &Commit).as_deref(), Some("Ctrl Enter"));
        assert_eq!(shortcut_in(&keymap, &Unbound), None);
    }

    #[test]
    fn the_binding_added_last_wins() {
        let keymap = Keymap::new(vec![
            KeyBinding::new("ctrl-c", Copy, None),
            KeyBinding::new("escape", Copy, None),
        ]);
        assert_eq!(shortcut_in(&keymap, &Copy).as_deref(), Some("Esc"));
    }
}
