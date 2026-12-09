//! Copying a selection as text. A focused table, tree or list answers the
//! `edit.copy` command and Ctrl+C by writing its selected rows to the
//! clipboard: tab-separated values for grids, which spreadsheets paste into
//! cells, and the application's own text for a list.
use crate::RunCommand;
use gpui_kit::{App, ClipboardItem, KeyDownEvent};

/// The command id every focused list, table and tree answers.
pub const COPY: &str = "edit.copy";

/// Rows of cells as tab-separated values, a line per row. A cell holding a
/// tab, a line break or a quote is quoted with its quotes doubled, as
/// spreadsheets write and read it.
pub fn tsv<C: AsRef<str>>(rows: impl IntoIterator<Item = impl IntoIterator<Item = C>>) -> String {
    let cell = |cell: C| {
        let cell = cell.as_ref();
        if cell.contains(['\t', '\n', '\r', '"']) {
            format!("\"{}\"", cell.replace('"', "\"\""))
        } else {
            cell.to_owned()
        }
    };
    let row = |row: Vec<C>| row.into_iter().map(cell).collect::<Vec<_>>().join("\t");
    let rows = rows.into_iter().map(|r| row(r.into_iter().collect()));
    rows.collect::<Vec<_>>().join("\n")
}

pub(crate) fn write(text: String, cx: &mut App) {
    cx.write_to_clipboard(ClipboardItem::new_string(text));
}

pub(crate) fn is_copy_key(event: &KeyDownEvent, cx: &App) -> bool {
    let keystroke = &event.keystroke;
    keystroke.key == "c" && keystroke.modifiers.secondary(cx) && !keystroke.modifiers.shift
}

pub(crate) fn is_copy_command(action: &RunCommand) -> bool {
    action.id == COPY
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_become_tab_separated_lines_with_quoted_specials() {
        for (rows, expected) in [
            (vec![vec!["A-101", "Plan", "1:50"]], "A-101\tPlan\t1:50"),
            (vec![vec!["a", "b"], vec!["", "d"]], "a\tb\n\td"),
            (
                vec![vec!["two\nlines", "tab\there"]],
                "\"two\nlines\"\t\"tab\there\"",
            ),
            (vec![vec!["say \"hi\""]], "\"say \"\"hi\"\"\""),
            (vec![], ""),
        ] {
            assert_eq!(tsv(rows), expected);
        }
    }
}
