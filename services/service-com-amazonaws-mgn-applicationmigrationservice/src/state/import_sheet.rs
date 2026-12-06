// SPDX-License-Identifier: CC0-1.0

//! The INVENTORY SHEET an import reads: the comma-separated migration-metadata file an
//! `StartImport` is pointed at, and the ONE reading of what each of its columns NAMES.
//!
//! An import file is a spreadsheet of the migration plan: each row names the wave, the
//! application and the source server that row places, and each COLUMN says which property
//! of which of those three it carries. The column names are the import template's, written
//! `<entity>:<property>` behind this service's own namespace label —
//! `mgn:wave:name`, `mgn:app:description` — so one row can carry properties of several
//! entities without two columns colliding. Source: the Application Migration Service user
//! guide's import/export pages, which publish that template; the entity and property
//! labels below are the ones it names, and the properties they set are the modelled members
//! of `Wave`, `Application` and `SourceServer`
//! (`smithy_query(query="shape",shape="Wave,Application,SourceServer")`).
//!
//! What a header is read as is settled HERE and nowhere else, so the import's own work
//! ([`super::imports`]) never looks at text:
//!
//! * surrounding whitespace is insignificant and the name is matched without regard to
//!   ASCII case, the way a spreadsheet column heading is written by hand;
//! * the leading namespace label is OPTIONAL — a sheet whose headings are already scoped to
//!   this service's columns spells it, one written without it names the same columns;
//! * an entity or property label this template does not publish is carried by no column, so
//!   the column is IGNORED rather than guessed at: an import file routinely carries columns
//!   for properties this emulator does not place.
//!
//! The parse itself is the `csv` crate's, so quoting, embedded separators and line endings
//! are read the way every other CSV reader in this tree reads them rather than by a second
//! hand-written scanner.

use std::collections::HashMap;

/// The namespace label the import template's column names are scoped by: this service's own
/// `arnNamespace` ([`super::ARN_NAMESPACE`]), which is how the template spells it.
const COLUMN_NAMESPACE: &str = super::ARN_NAMESPACE;

/// The separator between a column name's parts, as the template writes them.
const COLUMN_SEPARATOR: char = ':';

/// The entity labels the template publishes for a WAVE.
const WAVE_LABELS: &[&str] = &["wave"];

/// The entity labels the template publishes for an APPLICATION: its short label, which the
/// published template spells, and the entity's full name.
const APPLICATION_LABELS: &[&str] = &["app", "application"];

/// The entity labels the template publishes for a SOURCE SERVER, likewise.
const SOURCE_SERVER_LABELS: &[&str] = &["server", "source-server"];

/// The property labels that name an entity's NAME.
const NAME_LABELS: &[&str] = &["name"];

/// The property labels that name an entity's DESCRIPTION.
const DESCRIPTION_LABELS: &[&str] = &["description"];

/// The property labels that name a source server's ID — the `sourceServerID` a row maps to
/// its application.
const ID_LABELS: &[&str] = &["id", "source-server-id"];

/// Every column of this template, in the order the published template lays them out — the
/// order an export writes its header row in ([`super::export_sheet`]).
pub const SHEET_COLUMNS: &[SheetColumn] = &[
    SheetColumn::WaveName,
    SheetColumn::WaveDescription,
    SheetColumn::ApplicationName,
    SheetColumn::ApplicationDescription,
    SheetColumn::SourceServerId,
];

/// The heading the template publishes for `column`: the namespace label, the entity label
/// and the property label, in the spelling the published template uses.
///
/// The one place a heading is SPELLED, as [`column_of`] is the one place a heading is read,
/// and both work off the same labels — so what an export writes is what an import
/// recognises.
#[must_use]
pub fn heading_of(column: SheetColumn) -> String {
    let (entity, property) = match column {
        SheetColumn::WaveName => (WAVE_LABELS, NAME_LABELS),
        SheetColumn::WaveDescription => (WAVE_LABELS, DESCRIPTION_LABELS),
        SheetColumn::ApplicationName => (APPLICATION_LABELS, NAME_LABELS),
        SheetColumn::ApplicationDescription => (APPLICATION_LABELS, DESCRIPTION_LABELS),
        SheetColumn::SourceServerId => (SOURCE_SERVER_LABELS, ID_LABELS),
    };
    // The first label of each set is the one the published template spells; the others are
    // further spellings a sheet written by hand is read by.
    let entity = entity.first().copied().unwrap_or_default();
    let property = property.first().copied().unwrap_or_default();
    format!("{COLUMN_NAMESPACE}{COLUMN_SEPARATOR}{entity}{COLUMN_SEPARATOR}{property}")
}

/// Which property of which entity one column of an inventory sheet carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SheetColumn {
    WaveName,
    WaveDescription,
    ApplicationName,
    ApplicationDescription,
    SourceServerId,
}

/// One row of an inventory sheet, as the columns the header row named place it.
///
/// Every member is optional because a sheet carries only the columns its author needed: a
/// row that names an application and no wave places that application alone.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SheetRow {
    /// Which row of the FILE this is, the header row counting as the first — the
    /// `rowNumber` an import error reports, so a caller can open the file at the row the
    /// error is about.
    pub row_number: i64,
    pub wave_name: Option<String>,
    pub wave_description: Option<String>,
    pub application_name: Option<String>,
    pub application_description: Option<String>,
    pub source_server_id: Option<String>,
}

impl SheetRow {
    /// Whether this row places nothing at all: a blank line, or a line whose every placing
    /// column is empty.
    pub fn places_nothing(&self) -> bool {
        self.wave_name.is_none()
            && self.application_name.is_none()
            && self.source_server_id.is_none()
    }
}

/// Why a sheet could not be read as an inventory file at all, worded as the `rawError` of
/// the import error that reports it.
///
/// It names no text of the file: what is wrong is the shape of the sheet, and the file's own
/// bytes are the caller's data rather than something to quote back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SheetFault {
    /// The bytes are not a comma-separated file.
    NotSeparatedValues,
    /// The file carries no header row, so no column names anything.
    NoHeaderRow,
    /// No column of the header row is one the import template publishes.
    NoKnownColumn,
    /// The file carries more rows than one import places.
    TooManyRows(usize),
}

impl SheetFault {
    /// This fault as the sentence an import error carries.
    pub fn raw_error(&self) -> String {
        match self {
            Self::NotSeparatedValues => {
                "The import file could not be read as a comma-separated file.".to_string()
            }
            Self::NoHeaderRow => "The import file carries no header row.".to_string(),
            Self::NoKnownColumn => {
                "The import file's header row names no column of the import template."
                    .to_string()
            }
            Self::TooManyRows(limit) => format!(
                "The import file carries more than the maximum of {limit} rows."
            ),
        }
    }
}

/// Read `bytes` as an inventory sheet, answering its rows in file order.
///
/// `max_rows` bounds how many rows one import places; a file past it is read as nothing, so
/// a caller cannot grow the emulator's heap through an import.
pub fn read_sheet(bytes: &[u8], max_rows: usize) -> Result<Vec<SheetRow>, SheetFault> {
    let mut reader = ::csv::ReaderBuilder::new()
        // The header row is the one that names the columns, so it is read as a header
        // rather than as a row that places anything.
        .has_headers(true)
        // A row with fewer or more fields than the header named is read as far as it goes
        // instead of failing the whole file: one short row is a fault of that row.
        .flexible(true)
        .trim(::csv::Trim::All)
        .from_reader(bytes);

    let headers = reader
        .headers()
        .map_err(|error| sheet_fault(&error, SheetFault::NoHeaderRow))?
        .clone();
    if headers.is_empty() {
        return Err(SheetFault::NoHeaderRow);
    }
    // Every column the header named, by its position in a row. A position the template
    // publishes no column for carries no entry, so the values under it are never read.
    let columns: HashMap<usize, SheetColumn> = headers
        .iter()
        .enumerate()
        .filter_map(|(index, header)| column_of(header).map(|column| (index, column)))
        .collect();
    if columns.is_empty() {
        return Err(SheetFault::NoKnownColumn);
    }

    let mut rows: Vec<SheetRow> = Vec::new();
    for (offset, record) in reader.records().enumerate() {
        let record = record.map_err(|error| sheet_fault(&error, SheetFault::NotSeparatedValues))?;
        if rows.len() >= max_rows {
            return Err(SheetFault::TooManyRows(max_rows));
        }
        // The header row is the file's first row, so the first row that places anything is
        // its second.
        let row_number = i64::try_from(offset).unwrap_or(i64::MAX).saturating_add(2);
        let mut row = SheetRow {
            row_number,
            ..SheetRow::default()
        };
        for (index, value) in record.iter().enumerate() {
            let Some(column) = columns.get(&index) else {
                continue;
            };
            let value = value.trim();
            if value.is_empty() {
                continue;
            }
            let value = Some(value.to_string());
            match column {
                SheetColumn::WaveName => row.wave_name = value,
                SheetColumn::WaveDescription => row.wave_description = value,
                SheetColumn::ApplicationName => row.application_name = value,
                SheetColumn::ApplicationDescription => row.application_description = value,
                SheetColumn::SourceServerId => row.source_server_id = value,
            }
        }
        rows.push(row);
    }
    Ok(rows)
}

/// The fault a reader error establishes, logged rather than quoted into an answer: the
/// error's own text carries the caller's file.
fn sheet_fault(error: &::csv::Error, fault: SheetFault) -> SheetFault {
    ::tracing::debug!(error = %error, "an import file could not be read as a sheet");
    fault
}

/// Which column `header` names, or `None` for a heading the import template publishes no
/// column for.
pub fn column_of(header: &str) -> Option<SheetColumn> {
    let header = header.trim().to_ascii_lowercase();
    // The namespace label is optional, so it is stripped where it is spelled and the rest
    // of the name is read the same way either way.
    let scoped = header
        .strip_prefix(COLUMN_NAMESPACE)
        .and_then(|rest| rest.strip_prefix(COLUMN_SEPARATOR))
        .unwrap_or(&header);
    let (entity, property) = scoped.split_once(COLUMN_SEPARATOR)?;
    let (entity, property) = (entity.trim(), property.trim());
    if WAVE_LABELS.contains(&entity) {
        if NAME_LABELS.contains(&property) {
            return Some(SheetColumn::WaveName);
        }
        if DESCRIPTION_LABELS.contains(&property) {
            return Some(SheetColumn::WaveDescription);
        }
        return None;
    }
    if APPLICATION_LABELS.contains(&entity) {
        if NAME_LABELS.contains(&property) {
            return Some(SheetColumn::ApplicationName);
        }
        if DESCRIPTION_LABELS.contains(&property) {
            return Some(SheetColumn::ApplicationDescription);
        }
        return None;
    }
    if SOURCE_SERVER_LABELS.contains(&entity) && ID_LABELS.contains(&property) {
        return Some(SheetColumn::SourceServerId);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: a heading names the entity and the property it carries, behind an optional
    /// namespace label, matched without regard to case or surrounding whitespace; a heading
    /// naming a label the template does not publish carries no column.
    #[test]
    fn a_heading_names_one_entity_and_one_property() {
        let rows: &[(&str, &str, Option<SheetColumn>)] = &[
            (
                "the template's own spelling",
                "mgn:wave:name",
                Some(SheetColumn::WaveName),
            ),
            (
                "without the namespace label",
                "wave:name",
                Some(SheetColumn::WaveName),
            ),
            (
                "upper case",
                "MGN:WAVE:DESCRIPTION",
                Some(SheetColumn::WaveDescription),
            ),
            (
                "padded with spaces",
                "  mgn:app:name  ",
                Some(SheetColumn::ApplicationName),
            ),
            (
                "the application entity's full name",
                "mgn:application:description",
                Some(SheetColumn::ApplicationDescription),
            ),
            (
                "a source server id",
                "mgn:server:id",
                Some(SheetColumn::SourceServerId),
            ),
            (
                "the source server entity's full name",
                "mgn:source-server:source-server-id",
                Some(SheetColumn::SourceServerId),
            ),
            ("an entity the template does not name", "mgn:job:name", None),
            ("a property the template does not name", "mgn:wave:colour", None),
            ("no property at all", "mgn:wave", None),
            ("free text", "notes", None),
            ("empty", "", None),
        ];
        for (case, header, expected) in rows {
            let actual = column_of(header);
            assert_eq!(
                actual, *expected,
                "case {case:?} ({header:?}): expected {expected:?}, got {actual:?}"
            );
        }
    }

    /// RULE: the rows a sheet places are its lines after the header, numbered from the
    /// header as the first row, with each value taken from the column its heading named
    /// however the columns are ordered and whatever else the file carries.
    #[test]
    fn the_rows_are_read_from_the_columns_the_header_named() {
        let sheet = "mgn:app:description,notes,mgn:wave:name,mgn:app:name\n\
                     \"first, with a comma\",ignored,wave-one,app-one\n\
                     ,,wave-two,\n";
        let rows = read_sheet(sheet.as_bytes(), 10).expect("the sheet reads");
        assert_eq!(rows.len(), 2, "two rows follow the header, got {rows:?}");
        assert_eq!(
            rows[0],
            SheetRow {
                row_number: 2,
                wave_name: Some("wave-one".to_string()),
                wave_description: None,
                application_name: Some("app-one".to_string()),
                application_description: Some("first, with a comma".to_string()),
                source_server_id: None,
            },
            "the first row is read from its columns, got {:?}",
            rows[0]
        );
        assert_eq!(
            rows[1],
            SheetRow {
                row_number: 3,
                wave_name: Some("wave-two".to_string()),
                ..SheetRow::default()
            },
            "a row whose other columns are empty places only its wave, got {:?}",
            rows[1]
        );
    }

    /// RULE: the heading the template publishes for a column is a heading that column is
    /// read back from, for every column the template publishes.
    #[test]
    fn every_published_heading_reads_back_as_its_own_column() {
        for column in SHEET_COLUMNS.iter().copied() {
            let heading = heading_of(column);
            let actual = column_of(&heading);
            assert_eq!(
                actual,
                Some(column),
                "case {column:?} ({heading:?}): expected {column:?}, got {actual:?}"
            );
        }
    }

    /// RULE: a file that is no inventory sheet is read as the fault it is — no header row,
    /// no published column, or more rows than one import places — and never as a sheet that
    /// places nothing.
    #[test]
    fn a_file_that_is_no_sheet_reads_as_its_fault() {
        let rows: &[(&str, &str, usize, SheetFault)] = &[
            ("empty file", "", 10, SheetFault::NoHeaderRow),
            (
                "a header naming no published column",
                "server,ip\nweb-1,10.0.0.1\n",
                10,
                SheetFault::NoKnownColumn,
            ),
            (
                "more rows than one import places",
                "mgn:wave:name\na\nb\nc\n",
                2,
                SheetFault::TooManyRows(2),
            ),
        ];
        for (case, sheet, max_rows, expected) in rows {
            let actual = read_sheet(sheet.as_bytes(), *max_rows);
            assert_eq!(
                actual.as_ref().err(),
                Some(expected),
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
            assert!(
                !expected.raw_error().is_empty(),
                "case {case:?}: the fault must word an import error"
            );
        }
    }
}
