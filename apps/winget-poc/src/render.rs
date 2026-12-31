//! Minimal plain-text table rendering for the PoC CLI.

/// Replaces control characters (newlines, tabs) with spaces so table cells stay on one line.
pub(crate) fn clean(value: &str) -> String {
    value
        .chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect::<String>()
        .trim()
        .to_owned()
}

/// Formats an optional value, using `-` for `None`.
pub(crate) fn optional(value: Option<&str>) -> String {
    match value {
        Some(text) if !text.is_empty() => clean(text),
        _ => "-".to_owned(),
    }
}

/// Prints a left-aligned table with a separator line under the header.
pub(crate) fn print_table(headers: &[&str], rows: &[Vec<String>]) {
    let mut widths: Vec<usize> = headers
        .iter()
        .map(|header| header.chars().count())
        .collect();
    for row in rows {
        for (index, cell) in row.iter().enumerate().take(widths.len()) {
            widths[index] = widths[index].max(cell.chars().count());
        }
    }

    let header_cells: Vec<String> = headers.iter().map(|header| (*header).to_owned()).collect();
    println!("{}", format_row(&header_cells, &widths));
    let separator = widths
        .iter()
        .map(|width| "-".repeat(*width))
        .collect::<Vec<_>>()
        .join("  ");
    println!("{separator}");
    for row in rows {
        println!("{}", format_row(row, &widths));
    }
}

fn format_row(cells: &[String], widths: &[usize]) -> String {
    let last = cells.len().saturating_sub(1);
    cells
        .iter()
        .enumerate()
        .map(|(index, cell)| {
            let width = widths.get(index).copied().unwrap_or(0);
            let padding = width.saturating_sub(cell.chars().count());
            if index == last {
                cell.clone()
            } else {
                format!("{cell}{}", " ".repeat(padding))
            }
        })
        .collect::<Vec<_>>()
        .join("  ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_flattens_control_characters() {
        assert_eq!(clean("  Git\nGit\tHub \r\n"), "Git Git  Hub");
    }

    #[test]
    fn optional_uses_dash_for_missing_or_empty() {
        assert_eq!(optional(None), "-");
        assert_eq!(optional(Some("")), "-");
        assert_eq!(optional(Some("1.2.3")), "1.2.3");
    }

    #[test]
    fn format_row_pads_all_but_last_column() {
        let widths = [5, 3];
        let cells = vec!["ab".to_owned(), "x".to_owned()];
        assert_eq!(format_row(&cells, &widths), "ab     x");
    }
}
