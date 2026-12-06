// SPDX-License-Identifier: CC0-1.0

//! WRITING the inventory sheet an export delivers: the same comma-separated migration
//! metadata file an import reads ([`super::import_sheet`]), rendered from the rows the store
//! answered.
//!
//! One template, read in one place: the header row is spelled by
//! [`super::import_sheet::heading_of`] over the columns
//! [`super::import_sheet::SHEET_COLUMNS`] publishes, so a sheet this service exports is a
//! sheet it imports again — the headings cannot drift from the ones the reader recognises
//! because neither side spells them itself.
//!
//! The rendering itself is the `csv` crate's, so quoting, embedded separators and line
//! endings are written the way every other comma-separated file in this tree is written
//! rather than by a second hand-written formatter.

use super::import_sheet::{heading_of, SheetColumn, SheetRow, SHEET_COLUMNS};

/// Render `rows` as an inventory sheet: the template's header row, then one line per row,
/// with an empty field for a column that row carries nothing in.
///
/// `None` when the rows could not be rendered at all, which is the export reporting that it
/// has no sheet to deliver rather than delivering a partial one.
pub fn write_sheet(rows: &[SheetRow]) -> Option<String> {
    let mut writer = ::csv::Writer::from_writer(Vec::new());
    let headings: Vec<String> = SHEET_COLUMNS.iter().copied().map(heading_of).collect();
    written(writer.write_record(&headings))?;
    for row in rows {
        let record: Vec<&str> = SHEET_COLUMNS
            .iter()
            .copied()
            .map(|column| value_of(row, column))
            .collect();
        written(writer.write_record(&record))?;
    }
    let rendered = match writer.into_inner() {
        Ok(rendered) => rendered,
        Err(error) => {
            ::tracing::debug!(error = %error, "an export sheet could not be rendered");
            return None;
        }
    };
    // Every field above is a `String` this process already holds, so the rendering is text;
    // the conversion is still checked rather than assumed.
    match String::from_utf8(rendered) {
        Ok(sheet) => Some(sheet),
        Err(error) => {
            ::tracing::debug!(error = %error, "an export sheet rendered no text");
            None
        }
    }
}

/// Whether one record went into the sheet, logged rather than quoted into an answer.
fn written(result: Result<(), ::csv::Error>) -> Option<()> {
    match result {
        Ok(()) => Some(()),
        Err(error) => {
            ::tracing::debug!(error = %error, "an export sheet row could not be written");
            None
        }
    }
}

/// What `row` carries in `column`, or the empty field for a column it carries nothing in.
fn value_of(row: &SheetRow, column: SheetColumn) -> &str {
    let carried = match column {
        SheetColumn::WaveName => row.wave_name.as_deref(),
        SheetColumn::WaveDescription => row.wave_description.as_deref(),
        SheetColumn::ApplicationName => row.application_name.as_deref(),
        SheetColumn::ApplicationDescription => row.application_description.as_deref(),
        SheetColumn::SourceServerId => row.source_server_id.as_deref(),
    };
    carried.unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::super::import_sheet::read_sheet;
    use super::*;

    /// RULE: a sheet this service writes is a sheet it reads back unchanged — the rows go in
    /// the template's own columns, whatever they carry, including a value the separator or
    /// the quoting character appears in.
    #[test]
    fn a_written_sheet_reads_back_as_the_rows_it_was_written_from() {
        let cases: &[(&str, SheetRow)] = &[
            (
                "every column carried",
                SheetRow {
                    row_number: 2,
                    wave_name: Some("wave-one".to_string()),
                    wave_description: Some("the first wave".to_string()),
                    application_name: Some("billing".to_string()),
                    application_description: Some("the billing app".to_string()),
                    source_server_id: Some("s-0123456789abcdefg".to_string()),
                },
            ),
            (
                "a wave alone",
                SheetRow {
                    row_number: 2,
                    wave_name: Some("wave-two".to_string()),
                    ..SheetRow::default()
                },
            ),
            (
                "a value carrying the separator and a quote",
                SheetRow {
                    row_number: 2,
                    application_name: Some("billing".to_string()),
                    application_description: Some(
                        "first, \"second\"\nthird".to_string(),
                    ),
                    ..SheetRow::default()
                },
            ),
            (
                "a source server alone",
                SheetRow {
                    row_number: 2,
                    source_server_id: Some("s-abcdefghij0123456".to_string()),
                    ..SheetRow::default()
                },
            ),
        ];

        for (case, row) in cases {
            let sheet = write_sheet(std::slice::from_ref(row))
                .unwrap_or_else(|| panic!("case {case:?}: the sheet must render"));
            let read = read_sheet(sheet.as_bytes(), 10)
                .unwrap_or_else(|fault| panic!("case {case:?}: the sheet must read, got {fault:?}"));
            assert_eq!(
                read.as_slice(),
                std::slice::from_ref(row),
                "case {case:?}: expected the row back, got {read:?} from {sheet:?}"
            );
        }
    }

    /// RULE: a sheet with no row at all is still the template's header row, so a reader
    /// reads it as an inventory sheet that places nothing rather than as a file that is no
    /// sheet.
    #[test]
    fn an_empty_sheet_is_still_the_template_header() {
        let sheet = write_sheet(&[]).expect("an empty sheet must render");
        let read = read_sheet(sheet.as_bytes(), 10).expect("an empty sheet must read");
        assert!(
            read.is_empty(),
            "an empty sheet carries no row, got {read:?} from {sheet:?}"
        );
        for column in SHEET_COLUMNS.iter().copied() {
            let heading = heading_of(column);
            assert!(
                sheet.contains(&heading),
                "the header row names {heading:?}, got {sheet:?}"
            );
        }
    }
}
