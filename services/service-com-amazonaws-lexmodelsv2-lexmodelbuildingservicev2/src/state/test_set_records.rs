// SPDX-License-Identifier: CC0-1.0

//! The turns a test-set import reads out of the CSV its `importInputLocation` names.
//!
//! `StartImport` with a `testSetImportResourceSpecification` points at "the path inside the
//! Amazon S3 bucket pointing to the test-set CSV file"
//! (`smithy_query(query="shape",shape="TestSetImportInputLocation")`), and the test set the
//! import creates IS that file's content: `DescribeTestSet` reports `numTurns`, "the number
//! of turns in the test set", and `ListTestSetRecords` serves one `TestSetTurnRecord` per
//! turn. So the records are read from the object a caller staged, never invented, and a
//! turn's own members are the row's cells.
//!
//! The file is a delimited one whose FIRST row names the columns, which is how Amazon Lex
//! documents a test set to be prepared: one column saying whether the turn is the agent's or
//! the user's, one carrying what was said, one carrying the intent the turn is expected to
//! resolve to, the conversation the turn belongs to, and one column per expected slot value.
//! The names are matched case-insensitively and ignoring anything that is not a letter or a
//! digit ([`column_role`]), so a header written `Expected Output Intent`,
//! `expected_output_intent` or `ExpectedOutputIntent` is the same column; a file whose header
//! names none of them is not a test set this service can read and the import reports why.
//!
//! Reading is BOUNDED, because the bytes come from a caller's bucket: at most
//! [`TEST_SET_CSV_MAX_BYTES`] of CSV are fetched (the read itself is ranged) and at most
//! [`MAX_TEST_SET_RECORDS`] turns are kept, which is the modelled ceiling on a turn's own
//! `recordNumber` (range 1..200000,
//! `smithy_query(query="shape",shape="TestSetTurnRecord")`). It is synchronous CPU work over
//! caller bytes, so a caller runs it on the blocking pool (see `crate::ops::start_import`)
//! rather than on the worker serving the request.

use std::collections::HashMap;

use crate::ops::types::{
    AgentTurnSpecification, TestSetTurnRecord, TurnSpecification, UserTurnInputSpecification,
    UserTurnIntentOutput, UserTurnOutputSpecification, UserTurnSlotOutput,
    UserTurnSpecification, UtteranceInputSpecification,
};

/// How many bytes of test-set CSV one import reads.
///
/// A CHOSEN bound, and the one that keeps a caller's object off this process's back: the
/// file is fetched from a bucket the request names, so its size is the caller's choice and
/// the read is ranged to this. A file past it is refused rather than buffered whole.
pub const TEST_SET_CSV_MAX_BYTES: usize = 8 * 1024 * 1024;

/// How many turns one test set holds, which is the modelled ceiling on a turn's own
/// `recordNumber` (range 1..200000,
/// `smithy_query(query="shape",shape="TestSetTurnRecord")`): a turn past it could not be
/// numbered, so a file carrying more is refused rather than truncated.
pub const MAX_TEST_SET_RECORDS: usize = 200_000;

/// The largest `turnNumber` a turn may carry (range 0..30, same shape): a turn further into
/// its conversation than that cannot be numbered, so it carries no turn number at all
/// rather than one outside the shape.
const MAX_TURN_NUMBER: i32 = 30;

/// How many columns one prepared test set file names.
///
/// A CHOSEN bound, and the one that keeps the WIDTH of a caller's file off this process's
/// back the way [`MAX_TEST_SET_RECORDS`] keeps its length off it: the four columns a test
/// set is prepared with plus one per expected slot value, which is the modelled ceiling on
/// the slots of one intent many times over. A file declaring more is refused rather than
/// walked, so the work one import costs stays proportional to the bytes it read.
pub const MAX_TEST_SET_COLUMNS: usize = 256;

/// How many cells one import reads across the whole file — the product bound the two above
/// leave open, charged as the rows are read, so a file that is inside both of them but
/// multiplies them out is refused before anything proportional to that product runs.
pub const MAX_TEST_SET_CELLS: usize = 1_000_000;

/// How a row says the turn is the AGENT's, which is the turn whose content is a prompt.
/// Matched case-insensitively.
const AGENT_SOURCE: &str = "agent";

/// Why the CSV a test-set import names could not be read as a test set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TestSetInputRefused {
    /// Nothing is held at the address the import named, so there is no file to import.
    Absent,
    /// There is an object and it cannot be read as the CSV of a test set: it is larger than
    /// one import reads, or it is not text.
    Unreadable,
    /// The file's header names none of the columns a test set is prepared with.
    NoColumns,
    /// The file's header names more columns than one test set is prepared with
    /// ([`MAX_TEST_SET_COLUMNS`]), or the file holds more cells than one import reads
    /// ([`MAX_TEST_SET_CELLS`]).
    TooWide,
    /// The file carries a header and no turn under it.
    NoRecords,
    /// The file carries more turns than one test set holds
    /// ([`MAX_TEST_SET_RECORDS`]).
    TooManyRecords,
}

impl TestSetInputRefused {
    /// The reason an import job reports for a read that was refused.
    ///
    /// `DescribeImport` documents `failureReasons` as "one or more reasons why the import
    /// could not be completed", and this is the sentence for each way the named file was not
    /// a test set: it names what was wrong with the file and the bound it was past, and
    /// carries nothing else from the request.
    #[must_use]
    pub fn reason(self) -> String {
        match self {
            Self::Absent => "No test set file was found at the Amazon S3 location this import \
                 names. Upload the test set CSV to that location and start the import again."
                .to_string(),
            Self::Unreadable => format!(
                "The test set file at the Amazon S3 location this import names could not be \
                 read as a CSV document of at most {TEST_SET_CSV_MAX_BYTES} bytes."
            ),
            Self::NoColumns => format!(
                "The test set file names none of the columns a test set is prepared with \
                 ({}). Upload a CSV whose first row names them and start the import again.",
                COLUMN_LABELS.join(", ")
            ),
            Self::NoRecords => "The test set file carries no turn under its header row. \
                 Upload a CSV holding at least one turn and start the import again."
                .to_string(),
            Self::TooWide => format!(
                "The test set file names more than {MAX_TEST_SET_COLUMNS} columns, or holds \
                 more than {MAX_TEST_SET_CELLS} cells."
            ),
            Self::TooManyRecords => format!(
                "The test set file carries more than the {MAX_TEST_SET_RECORDS} turns one \
                 test set holds."
            ),
        }
    }
}

/// How the columns a test set is prepared with are named, in the order a prepared file lays
/// them out. Quoted in the refusal for a file that names none of them, so a caller is told
/// what a test set file looks like.
const COLUMN_LABELS: [&str; 4] = [
    "Conversation Id",
    "Source",
    "Input",
    "Expected Output Intent",
];

/// Which column of a prepared test set file a header cell names, or `None` for a cell that
/// names none of them.
///
/// The cell is normalised to its letters and digits, lowercased, so the same column is
/// recognised however the file spells it; the match is on what the name CONTAINS, so
/// `Conversation Id`, `Conversation #` and `conversationNumber` are one column, and
/// `Line #` / `Record Number` is the row's own number, which this service numbers itself.
fn column_role(cell: &str) -> Option<Column> {
    let normalised: String = cell
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect();
    if normalised.is_empty() {
        return None;
    }
    if normalised.contains("conversation") {
        return Some(Column::Conversation);
    }
    if normalised.contains("source") {
        return Some(Column::Source);
    }
    // The expected intent is read BEFORE the input, because `Expected Output Intent`
    // contains neither "input" nor, on its own, anything else this reads — while a column
    // called `Input` must not be taken for it.
    if normalised.contains("intent") {
        return Some(Column::Intent);
    }
    if normalised.contains("input") || normalised.contains("utterance") {
        return Some(Column::Input);
    }
    if normalised.contains("line") || normalised.contains("record") || normalised.contains("number")
    {
        return Some(Column::RecordNumber);
    }
    None
}

/// One column of a prepared test set file this service reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Column {
    /// The conversation the turn belongs to.
    Conversation,
    /// Whether the turn is the agent's or the user's.
    Source,
    /// What was said in the turn.
    Input,
    /// The intent the turn is expected to resolve to.
    Intent,
    /// The row's own number, which this service numbers itself.
    RecordNumber,
}

/// Where each column this service reads sits in the file, read off its header row.
#[derive(Debug, Default)]
struct Columns {
    conversation: Option<usize>,
    source: Option<usize>,
    input: Option<usize>,
    intent: Option<usize>,
    /// The columns after the expected-intent one, each naming one expected slot value by
    /// its own header, keyed by the column's position.
    ///
    /// Keyed rather than listed, so reading one row's slot values costs that row's own
    /// width rather than the header's: a wide header cannot make the work of each row
    /// proportional to it.
    slots: HashMap<usize, String>,
}

impl Columns {
    /// The columns `header` names, or `None` when it names none of them — a file that is
    /// not a prepared test set.
    fn of(header: &[String]) -> Option<Self> {
        let mut columns = Self::default();
        let mut named = Vec::new();
        for (index, cell) in header.iter().enumerate() {
            match column_role(cell) {
                Some(Column::Conversation) if columns.conversation.is_none() => {
                    columns.conversation = Some(index);
                }
                Some(Column::Source) if columns.source.is_none() => columns.source = Some(index),
                Some(Column::Input) if columns.input.is_none() => columns.input = Some(index),
                Some(Column::Intent) if columns.intent.is_none() => columns.intent = Some(index),
                _ => named.push((index, cell.trim().to_string())),
            }
        }
        // Every column after the expected-intent one names one expected slot value, by its
        // own header: a prepared file lays the slots out there, one column per slot.
        let intent_at = columns.intent.unwrap_or(0);
        columns.slots = named
            .into_iter()
            .filter(|(index, name)| *index > intent_at && !name.is_empty())
            .collect();
        let names_a_column = columns.conversation.is_some()
            || columns.source.is_some()
            || columns.input.is_some()
            || columns.intent.is_some();
        names_a_column.then_some(columns)
    }
}

/// The turns the CSV `bytes` carries, in the order the file lays them out, or why the file
/// is not a test set.
///
/// Every value of every turn comes from the row it was read out of; the only thing this
/// service numbers itself is the `recordNumber`, which is the row's position in the file,
/// and the `turnNumber`, which is the turn's position inside its own conversation.
///
/// BOUNDED in every direction a caller's file can grow: its bytes
/// ([`TEST_SET_CSV_MAX_BYTES`], charged by the ranged read as well), its rows
/// ([`MAX_TEST_SET_RECORDS`]), its width ([`MAX_TEST_SET_COLUMNS`]) and the cells those two
/// multiply out to ([`MAX_TEST_SET_CELLS`]), each charged as the rows are read so the bound
/// precedes the growth. Reading one row then costs that row's own width, so the whole read
/// is proportional to the cells it was allowed.
pub fn read_test_set_records(bytes: &[u8]) -> Result<Vec<TestSetTurnRecord>, TestSetInputRefused> {
    if bytes.len() > TEST_SET_CSV_MAX_BYTES {
        return Err(TestSetInputRefused::Unreadable);
    }
    let mut reader = ::csv::ReaderBuilder::new()
        .flexible(true)
        .has_headers(false)
        .from_reader(bytes);
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut cells_read: usize = 0;
    for row in reader.records() {
        // A row that cannot be read is not text this service can take a turn out of, so the
        // file is refused rather than imported half.
        let row = row.map_err(|_| TestSetInputRefused::Unreadable)?;
        if row.len() > MAX_TEST_SET_COLUMNS {
            return Err(TestSetInputRefused::TooWide);
        }
        cells_read = cells_read.saturating_add(row.len());
        if cells_read > MAX_TEST_SET_CELLS {
            return Err(TestSetInputRefused::TooWide);
        }
        let cells: Vec<String> = row.iter().map(str::to_string).collect();
        if cells.iter().all(|cell| cell.trim().is_empty()) {
            continue;
        }
        rows.push(cells);
        if rows.len() > MAX_TEST_SET_RECORDS + 1 {
            return Err(TestSetInputRefused::TooManyRecords);
        }
    }
    let mut rows = rows.into_iter();
    let header = rows.next().ok_or(TestSetInputRefused::NoColumns)?;
    let columns = Columns::of(&header).ok_or(TestSetInputRefused::NoColumns)?;
    let rows: Vec<Vec<String>> = rows.collect();
    if rows.is_empty() {
        return Err(TestSetInputRefused::NoRecords);
    }
    if rows.len() > MAX_TEST_SET_RECORDS {
        return Err(TestSetInputRefused::TooManyRecords);
    }

    let mut turns_so_far: HashMap<String, i32> = HashMap::new();
    let mut records = Vec::with_capacity(rows.len());
    for (index, row) in rows.iter().enumerate() {
        let cell = |at: Option<usize>| {
            at.and_then(|at| row.get(at))
                .map(|cell| cell.trim().to_string())
                .filter(|cell| !cell.is_empty())
        };
        let conversation_id = cell(columns.conversation);
        let turn_number = conversation_id.as_ref().map(|conversation| {
            let turn = turns_so_far.entry(conversation.clone()).or_insert(-1);
            *turn += 1;
            *turn
        });
        records.push(TestSetTurnRecord {
            // The row's position in the file, 1-based: the modelled `recordNumber` is
            // "the record number associated with the turn" and starts at 1.
            record_number: i64::try_from(index + 1).unwrap_or(i64::MAX),
            conversation_id,
            // Absent where the turn is in no conversation, and where it is further into one
            // than a turn number reaches.
            turn_number: turn_number.filter(|turn| (0..=MAX_TURN_NUMBER).contains(turn)),
            turn_specification: turn_specification(&cell, &columns, row),
        });
    }
    Ok(records)
}

/// The turn one row states: the agent's prompt where the row says the turn is the agent's,
/// and otherwise the user's utterance with the intent and the slot values it is expected to
/// resolve to.
fn turn_specification(
    cell: &impl Fn(Option<usize>) -> Option<String>,
    columns: &Columns,
    row: &[String],
) -> TurnSpecification {
    let input = cell(columns.input).unwrap_or_default();
    let agent = cell(columns.source)
        .is_some_and(|source| source.eq_ignore_ascii_case(AGENT_SOURCE));
    if agent {
        return TurnSpecification {
            agent_turn: Some(AgentTurnSpecification {
                agent_prompt: input,
            }),
            user_turn: None,
        };
    }
    // Read by walking THIS ROW's cells and looking each one's column up, so the cost is the
    // row's own width rather than the header's however many columns the file declared.
    let slots: HashMap<String, UserTurnSlotOutput> = row
        .iter()
        .enumerate()
        .filter_map(|(index, value)| {
            let name = columns.slots.get(&index)?;
            let value = value.trim();
            (!value.is_empty()).then(|| {
                (
                    name.clone(),
                    UserTurnSlotOutput {
                        value: Some(value.to_string()),
                        values: None,
                        sub_slots: None,
                    },
                )
            })
        })
        .collect();
    TurnSpecification {
        agent_turn: None,
        user_turn: Some(UserTurnSpecification {
            input: UserTurnInputSpecification {
                // The file carries what was SAID, so the utterance is the text one; an
                // audio test set names its recordings in the same column, which is the
                // text of this turn's input either way.
                utterance_input: UtteranceInputSpecification {
                    text_input: Some(input),
                    audio_input: None,
                },
                request_attributes: None,
                session_state: None,
            },
            expected: UserTurnOutputSpecification {
                intent: UserTurnIntentOutput {
                    name: cell(columns.intent).unwrap_or_default(),
                    slots: (!slots.is_empty()).then_some(slots),
                },
                active_contexts: None,
                transcript: None,
            },
        }),
    }
}
