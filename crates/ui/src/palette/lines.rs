//! What the palette lists for `line:`: the line of the editor's file that the query numbers.

use components::{IconName, PaletteEntry, TrailingText};

use super::{
    Action, Confirm,
    results::{Item, Query, Results, empty, one_section},
};

pub(super) fn results(query: &Query) -> Results {
    let Some(file) = query.file else {
        return empty("No file is open", "Open a file to go to one of its lines");
    };
    let name = file.path().file_name().unwrap_or_default();
    let name = name.to_string_lossy();
    let count = file.line_count().max(1);
    let length = match count {
        1 => format!("{name} has 1 line"),
        count => format!("{name} has {count} lines"),
    };
    let typed = query.text.trim();
    if typed.is_empty() {
        return empty("Type a line number", length);
    }
    let Ok(number) = typed.parse::<usize>() else {
        return empty("That isn't a line number", length);
    };
    // A number past the end goes to the last line.
    let number = number.clamp(1, count);
    let text = file.text();
    let line = text.get_line(number - 1).map(|line| line.to_string());
    let go = Item {
        entry: PaletteEntry::new(format!("Go to line {number}"))
            .icon(IconName::CornerDownRight)
            .code_detail(line.unwrap_or_default().trim().to_string())
            .trailing(TrailingText::new(format!("of {count}")))
            .hints(query.hint(&Confirm, "Go")),
        action: Action::GoToLine(number - 1),
        secondary: Action::None,
        narrow: None,
    };
    one_section(&name, vec![go])
}
