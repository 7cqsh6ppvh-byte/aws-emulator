// SPDX-License-Identifier: CC0-1.0

//! The DATA PROFILE a run of a PROFILE job computes: what a profile job "analyzes a
//! dataset, to determine its size, data types, data distribution, and more" (model:
//! `Job$Type`) answers with, as the JSON document the run writes to the job's output
//! location.
//!
//! The profile is a FUNCTION of the rows the run read ([`super::tabular_data::Table`]) and
//! of the sample the job was created with (model: `Job$JobSample` — "a sample
//! configuration for profile jobs only, which determines the number of rows on which the
//! profile job is run"): nothing in it is a constant, and nothing in it is read from the
//! request that started the run. The job's name and the minted run id are the only values
//! carried over, and they identify the work that produced the document.
//!
//! The document is encoded by `serde_json` — a maintained crate — in this module's own
//! member order; nothing here writes JSON by hand. Every count is over the SAMPLED rows,
//! so a job sampling 20 rows of a larger dataset reports statistics of those 20.

use std::collections::{BTreeMap, HashSet};

use serde::Serialize;
use serde_json::Value;

use super::tabular_data::{Cell, Table, MAX_OUTPUT_BYTES};
use crate::ops::types::JobSample;

/// The sampling mode that profiles the whole dataset: "FULL_DATASET - The profile job is
/// run on the entire dataset" (model: `JobSample$Mode`). The other modelled mode,
/// `CUSTOM_ROWS`, "is run on the number of rows specified in the `Size` parameter".
const FULL_DATASET_SAMPLE_MODE: &str = "FULL_DATASET";

/// The type a profile reports for a column whose every value is a whole number.
///
/// The three types below are the ones this emulator reads out of the values a column
/// holds: a dataset's object carries text, and the type of a column is the narrowest
/// reading every one of its values admits.
const INT_COLUMN_TYPE: &str = "int";

/// The type reported for a column whose every value is a number but not every one of them
/// a whole number. See [`INT_COLUMN_TYPE`].
const DOUBLE_COLUMN_TYPE: &str = "double";

/// The type reported for a column holding a value that is not a number, and for a column
/// holding no value at all. See [`INT_COLUMN_TYPE`].
const STRING_COLUMN_TYPE: &str = "string";

/// The data profile of one run, as the members the document carries: which work produced
/// it, how many rows it was computed over, and the per-column statistics.
///
/// The member names are the document's own (`jobName`, `jobRunId`, `sampleSize`,
/// `duplicateRowsCount`, `columns`), which is what the camel-case renaming below writes.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DataProfile {
    /// The `Name` of the job whose run computed this profile.
    pub job_name: String,
    /// The `RunId` `StartJobRun` answered for that run.
    pub job_run_id: String,
    /// How many rows the profile was computed over: the dataset's rows, narrowed by the
    /// job's `JobSample`.
    pub sample_size: usize,
    /// How many of those rows repeat a row that appears earlier in the sample.
    pub duplicate_rows_count: usize,
    /// One entry per column of the dataset, in the dataset's own column order.
    pub columns: Vec<ColumnProfile>,
}

/// The statistics of ONE column: its name and type, how many of the sampled rows hold no
/// value for it, how its values are distributed, and — for a numeric column — the
/// aggregates over the values themselves.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ColumnProfile {
    /// The column's name, as the dataset holds it.
    pub name: String,
    /// The column's type ([`INT_COLUMN_TYPE`], [`DOUBLE_COLUMN_TYPE`],
    /// [`STRING_COLUMN_TYPE`]).
    #[serde(rename = "type")]
    pub value_type: &'static str,
    /// How many sampled rows hold NO value for this column.
    pub missing_values_count: usize,
    /// How many different values the column holds across the sampled rows.
    pub distinct_values_count: usize,
    /// How many of those values appear in exactly ONE sampled row.
    pub unique_values_count: usize,
    /// The smallest value of a numeric column; absent for a column that holds a value
    /// that is not a number, which has no numeric aggregate to report.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min: Option<Value>,
    /// The largest value of a numeric column. See [`ColumnProfile::min`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max: Option<Value>,
    /// The sum of the values of a numeric column. See [`ColumnProfile::min`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sum: Option<Value>,
}

/// The profile `table` holds, as the run `run_id` of the job `job_name` computes it over
/// the rows `sample` selects.
#[must_use]
pub fn profile_of(
    job_name: &str,
    run_id: &str,
    table: &Table,
    sample: Option<&JobSample>,
) -> DataProfile {
    let rows = sampled_rows(&table.rows, sample);
    DataProfile {
        job_name: job_name.to_string(),
        job_run_id: run_id.to_string(),
        sample_size: rows.len(),
        duplicate_rows_count: duplicate_rows(rows),
        columns: table
            .columns
            .iter()
            .enumerate()
            .map(|(index, name)| column_profile(name, index, rows))
            .collect(),
    }
}

/// `profile` as the bytes of the JSON object the run writes, or the reason the run could
/// not produce them.
///
/// The encoded document is held to [`MAX_OUTPUT_BYTES`], the same ceiling every other
/// object a run writes is held to, so a dataset with very many columns fails the run
/// rather than writing an unbounded object.
pub fn document(profile: &DataProfile) -> Result<Vec<u8>, String> {
    let bytes = serde_json::to_vec(profile)
        .map_err(|error| format!("The data profile could not be written: {error}"))?;
    if bytes.len() > MAX_OUTPUT_BYTES {
        return Err(format!(
            "The data profile is larger than the {MAX_OUTPUT_BYTES} bytes this emulator writes in \
             one output file."
        ));
    }
    Ok(bytes)
}

/// The rows a profile run is performed on: all of them under
/// [`FULL_DATASET_SAMPLE_MODE`], and the first `Size` of them under the row-counted mode
/// — "the profile job is run on the specified number of rows" (model: `JobSample$Size`).
///
/// A sample whose mode is the row-counted one but which names no size reads every row:
/// there is no number of rows to narrow to. A negative size reads none.
fn sampled_rows<'rows>(rows: &'rows [Vec<Cell>], sample: Option<&JobSample>) -> &'rows [Vec<Cell>] {
    let mode = sample
        .and_then(|sample| sample.mode.as_deref())
        .unwrap_or(FULL_DATASET_SAMPLE_MODE);
    if mode == FULL_DATASET_SAMPLE_MODE {
        return rows;
    }
    match sample.and_then(|sample| sample.size) {
        Some(size) => {
            let size = usize::try_from(size).unwrap_or(0);
            &rows[..size.min(rows.len())]
        }
        None => rows,
    }
}

/// How many of `rows` repeat a row that appears earlier in the sample: the sample's size
/// less the number of DIFFERENT rows in it.
fn duplicate_rows(rows: &[Vec<Cell>]) -> usize {
    let distinct: HashSet<&Vec<Cell>> = rows.iter().collect();
    rows.len().saturating_sub(distinct.len())
}

/// The statistics of the column named `name`, at position `index`, over `rows`.
fn column_profile(name: &str, index: usize, rows: &[Vec<Cell>]) -> ColumnProfile {
    // How often each value is held, which is what distinguishes the values a column HAS
    // (`distinctValuesCount`) from the values only ONE row carries
    // (`uniqueValuesCount`).
    let mut held: BTreeMap<&str, usize> = BTreeMap::new();
    for row in rows {
        if let Some(value) = present(Table::cell_at(row, index)) {
            *held.entry(value).or_default() += 1;
        }
    }
    let present_count: usize = held.values().sum();
    let aggregates = numeric_aggregates(&held);
    ColumnProfile {
        name: name.to_string(),
        value_type: aggregates.as_ref().map_or(STRING_COLUMN_TYPE, |aggregates| {
            aggregates.value_type
        }),
        missing_values_count: rows.len().saturating_sub(present_count),
        distinct_values_count: held.len(),
        unique_values_count: held.values().filter(|count| **count == 1).count(),
        min: aggregates.as_ref().map(|aggregates| aggregates.min.clone()),
        max: aggregates.as_ref().map(|aggregates| aggregates.max.clone()),
        sum: aggregates.map(|aggregates| aggregates.sum),
    }
}

/// The value a cell holds for the statistics, or `None` when the row holds NO value for
/// the column: a NULL cell, and a cell holding only whitespace, which is what a document
/// carrying an empty field holds.
fn present(cell: Option<&str>) -> Option<&str> {
    cell.filter(|value| !value.trim().is_empty())
}

/// The numeric aggregates of a column and the type they are reported under, or `None`
/// when the column holds a value that is not a number — in which case the column is
/// [`STRING_COLUMN_TYPE`] and has no numeric aggregate.
struct NumericAggregates {
    value_type: &'static str,
    min: Value,
    max: Value,
    sum: Value,
}

/// The aggregates over the values `held` carries, each counted as many times as it is
/// held, so the sum is over the ROWS rather than over the distinct values.
///
/// A column whose every value reads as a whole number is reported as
/// [`INT_COLUMN_TYPE`] and its aggregates as whole numbers; one whose values all read as
/// numbers but not all as whole numbers is [`DOUBLE_COLUMN_TYPE`]. A value that reads as
/// no finite number at all makes the column a text column, so a column holding one
/// reports no aggregate. A column holding no value has no aggregate either.
fn numeric_aggregates(held: &BTreeMap<&str, usize>) -> Option<NumericAggregates> {
    if held.is_empty() {
        return None;
    }
    let mut whole: Vec<(i64, usize)> = Vec::with_capacity(held.len());
    let mut fractional: Vec<(f64, usize)> = Vec::with_capacity(held.len());
    for (value, count) in held {
        let trimmed = value.trim();
        match trimmed.parse::<i64>() {
            Ok(number) => whole.push((number, *count)),
            Err(_) => {
                let number = trimmed
                    .parse::<f64>()
                    .ok()
                    .filter(|number| number.is_finite())?;
                fractional.push((number, *count));
            }
        }
    }
    if fractional.is_empty() {
        return Some(whole_aggregates(&whole));
    }
    // One column, one type: a column holding both whole and fractional numbers is read as
    // the wider of the two, so its aggregates are reported as fractional numbers.
    let mut numbers: Vec<(f64, usize)> = fractional;
    numbers.extend(
        whole
            .into_iter()
            .map(|(number, count)| (number as f64, count)),
    );
    Some(fractional_aggregates(&numbers))
}

/// The aggregates of a whole-number column. The sum is accumulated in the wider integer
/// so it cannot overflow the values it is over, and is reported as a fractional number
/// when it is larger than a whole number of this type carries.
fn whole_aggregates(numbers: &[(i64, usize)]) -> NumericAggregates {
    let min = numbers.iter().map(|(number, _)| *number).min();
    let max = numbers.iter().map(|(number, _)| *number).max();
    let sum: i128 = numbers
        .iter()
        .map(|(number, count)| i128::from(*number) * (*count as i128))
        .sum();
    NumericAggregates {
        value_type: INT_COLUMN_TYPE,
        min: min.map_or(Value::Null, Value::from),
        max: max.map_or(Value::Null, Value::from),
        sum: i64::try_from(sum).map_or_else(|_| number(sum as f64), Value::from),
    }
}

/// The aggregates of a column read as fractional numbers.
fn fractional_aggregates(numbers: &[(f64, usize)]) -> NumericAggregates {
    let min = numbers
        .iter()
        .map(|(number, _)| *number)
        .fold(f64::INFINITY, f64::min);
    let max = numbers
        .iter()
        .map(|(number, _)| *number)
        .fold(f64::NEG_INFINITY, f64::max);
    let sum: f64 = numbers
        .iter()
        .map(|(number, count)| *number * (*count as f64))
        .sum();
    NumericAggregates {
        value_type: DOUBLE_COLUMN_TYPE,
        min: number(min),
        max: number(max),
        sum: number(sum),
    }
}

/// A fractional number as the JSON number the document carries. JSON has no form for a
/// value that is not a finite number, so such an aggregate is carried as a null.
fn number(value: f64) -> Value {
    serde_json::Number::from_f64(value).map_or(Value::Null, Value::Number)
}
