//! Excel files. Values are given as they are stored, not as they are shown: 0.19 and not 19 %.
//! That is exact, and does not depend on the language of whoever wrote the file.

use super::office::{damaged, one_line, table, Package};
use super::{PageAnswer, Refusal};
use calamine::{Data, ExcelDateTime, Range, Reader, SheetType, SheetVisible, Xlsx};
use std::io::Cursor;

pub(super) fn read(
    package: &mut Package,
    data: Vec<u8>,
    file: &str,
) -> Result<(String, Vec<PageAnswer>), Refusal> {
    let mut book: Xlsx<_> = Xlsx::new(Cursor::new(data)).map_err(|_| damaged(file))?;
    let sheets = book.sheets_metadata().to_vec();
    if package.has("xl/media/") {
        package.warn("the workbook contains pictures, which were left out");
    }
    if package.has("xl/charts/") {
        package.warn("the workbook contains charts; only the cells were read");
    }
    if package.has("xl/comments") || package.has("xl/threadedComments") {
        package.warn("comments on cells were left out");
    }
    let mut document = Vec::new();
    let mut pages = Vec::new();
    for (index, sheet) in sheets.iter().enumerate() {
        let number = index + 1;
        let hidden = match sheet.visible {
            SheetVisible::Visible => "",
            _ => ", hidden",
        };
        document.push(format!("<!-- sheet {number}{hidden} -->"));
        document.push(format!("## {}", one_line(&sheet.name)));
        let mut answer = PageAnswer::default();
        if sheet.typ == SheetType::WorkSheet {
            match book.worksheet_range(&sheet.name) {
                Ok(cells) => {
                    let missing = book.worksheet_formula(&sheet.name).map_or(0, |formulas| {
                        let empty = |(row, column): (usize, usize)| {
                            let (top, left) = formulas.start().unwrap_or_default();
                            let place = (top + row as u32, left + column as u32);
                            matches!(cells.get_value(place), None | Some(Data::Empty))
                        };
                        let used = formulas.used_cells();
                        used.filter(|(row, column, _)| empty((*row, *column)))
                            .count()
                    });
                    if missing > 0 {
                        package.warn(format!(
                            "sheet {number}: {missing} formulas have no stored result; open and \
                             save the file in a spreadsheet program first"
                        ));
                    }
                    if let Some(text) = content(&cells) {
                        answer.characters = text.chars().filter(|c| c.is_alphanumeric()).count();
                        document.push(text);
                    }
                }
                Err(_) => package.warn(format!("sheet {number} could not be read")),
            }
        }
        pages.push(answer);
    }
    Ok((document.join("\n\n"), pages))
}

/// The used cells, and where they are, so that a cell can be named as in the program.
fn content(cells: &Range<Data>) -> Option<String> {
    let used = cells
        .used_cells()
        .filter(|(_, _, value)| !text(value).is_empty());
    let (mut top, mut left, mut bottom, mut right) = (usize::MAX, usize::MAX, 0, 0);
    for (row, column, _) in used {
        (top, bottom) = (top.min(row), bottom.max(row));
        (left, right) = (left.min(column), right.max(column));
    }
    if top == usize::MAX {
        return None;
    }
    let rows = cells.rows().skip(top).take(bottom - top + 1);
    let rows: Vec<Vec<String>> = rows
        .map(|row| row[left..=right].iter().map(text).collect())
        .collect();
    let (first_row, first_column) = cells.start().unwrap_or_default();
    let name = |row: usize, column: usize| {
        let column = column_name(first_column as usize + column);
        format!("{column}{}", first_row as usize + row + 1)
    };
    let place = format!("Cells {}:{}", name(top, left), name(bottom, right));
    Some(format!("{place}\n\n{}", table(&rows)))
}

fn column_name(mut index: usize) -> String {
    let mut name = String::new();
    loop {
        name.insert(0, char::from(b'A' + (index % 26) as u8));
        if index < 26 {
            return name;
        }
        index = index / 26 - 1;
    }
}

fn text(value: &Data) -> String {
    match value {
        Data::Empty => String::new(),
        Data::String(text) | Data::DateTimeIso(text) | Data::DurationIso(text) => {
            text.trim().to_owned()
        }
        Data::Int(number) => number.to_string(),
        Data::Float(number) => number_text(*number),
        Data::Bool(yes) => if *yes { "TRUE" } else { "FALSE" }.into(),
        Data::Error(error) => error.to_string(),
        Data::DateTime(moment) => moment_text(moment),
    }
}

/// Excel keeps 15 digits. The computer's own rounding errors begin behind them.
fn number_text(number: f64) -> String {
    let rounded = format!("{number:.14e}").parse().unwrap_or(number);
    if rounded == 0.0 {
        "0".into()
    } else {
        rounded.to_string()
    }
}

fn moment_text(moment: &ExcelDateTime) -> String {
    if moment.is_duration() {
        let seconds = (moment.as_f64() * 86400.0).round();
        let sign = if seconds < 0.0 { "-" } else { "" };
        let seconds = seconds.abs() as u64;
        let (minutes, seconds) = (seconds / 60, seconds % 60);
        return format!("{sign}{}:{:02}:{seconds:02}", minutes / 60, minutes % 60);
    }
    let (year, month, day, hour, minute, second, _) = moment.to_ymd_hms_milli();
    let date = format!("{year:04}-{month:02}-{day:02}");
    let time = format!("{hour:02}:{minute:02}:{second:02}");
    let days = moment.as_f64();
    if (0.0..1.0).contains(&days) {
        time
    } else if days.fract() == 0.0 {
        date
    } else {
        format!("{date} {time}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn columns_have_letters() {
        let names = [0, 25, 26, 701, 702].map(column_name);
        assert_eq!(names, ["A", "Z", "AA", "ZZ", "AAA"]);
    }

    #[test]
    fn numbers_lose_only_rounding_errors() {
        assert_eq!(number_text(0.1 + 0.2), "0.3");
        assert_eq!(number_text(1250.0), "1250");
        assert_eq!(number_text(-0.0), "0");
        assert_eq!(number_text(123456789.12), "123456789.12");
    }
}
