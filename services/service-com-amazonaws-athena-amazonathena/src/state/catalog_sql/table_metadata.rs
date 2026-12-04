// SPDX-License-Identifier: CC0-1.0

//! What the Data Catalog REPORTS about one table: its columns and their types, the names of
//! those columns, the properties the catalog holds for it, and the statement it would be
//! defined by.
//!
//! These are the answers of Athena's `DESCRIBE`, `SHOW COLUMNS`, `SHOW TBLPROPERTIES` and
//! `SHOW CREATE TABLE` ([`super::hive_metadata`] reads the statements). Every one of them is
//! performed by Athena's HIVE DDL engine against the catalog entry, so each answers out of
//! the ONE catalog `AwsDataCatalog` names — what a client registered through `AWSGlue` is
//! what these report — and each reports its result in that engine's own shape: the columns it
//! answers with carry Hive's names for them and its character columns are Hive's `string`
//! ([`super::super::query_engine::hive_string_column`]).

use ::service_com_amazonaws_glue_awsglue::state as glue_state;

use crate::ops::types::{Datum, Row};

use super::ddl;
use super::statement::Relation;
use super::{Failure, StoredResultSet};

/// The columns a `DESCRIBE` result set carries, as the Hive DDL engine that answers that
/// statement names them: the column, the type it is declared with, and its comment.
const DESCRIBE_COLUMNS: [&str; 3] = ["col_name", "data_type", "comment"];

/// How wide the Hive DDL engine writes each field of a `DESCRIBE` answer.
///
/// RECORDED behaviour: the rows of a described table carry the column name and its type
/// padded to this width, which is how that engine lays its text output out.
const DESCRIBE_FIELD_WIDTH: usize = 20;

/// The column a `SHOW COLUMNS` result set carries.
const COLUMN_NAME_COLUMN: &str = "field";

/// The columns a `SHOW TBLPROPERTIES` result set carries: the property and its value.
const PROPERTY_COLUMNS: [&str; 2] = ["prpt_name", "prpt_value"];

/// The column a `SHOW CREATE TABLE` result set carries.
const CREATE_TABLE_COLUMN: &str = "createtab_stmt";

/// Report the columns of the table a `DESCRIBE` names, and the type each is declared with.
///
/// Every column the table addresses, in the order a read of the table expands them — the
/// stored columns and then the partition keys, which are columns of the table like any others
/// ([`ddl::relation_columns`]) — each as the name, the declared type and the comment the
/// catalog records for it.
pub fn describe_table(
    store: &glue_state::ComAmazonawsGlueAwsglueState,
    catalog_id: &str,
    target: &Relation,
) -> Result<StoredResultSet, Failure> {
    let table = stored_table(store, catalog_id, target)?;
    let rows = ddl::relation_columns(table)
        .iter()
        .map(|column| {
            vec![
                padded(&column.name),
                padded(&column.data_type),
                column.comment.clone().unwrap_or_default(),
            ]
        })
        .collect();
    Ok(result_set(&DESCRIBE_COLUMNS, rows))
}

/// Report the names of the columns of the table a `SHOW COLUMNS` names.
///
/// The same columns [`describe_table`] reports, as their names alone: the statement "lists the
/// columns in the schema for a base table or a view".
pub fn show_columns(
    store: &glue_state::ComAmazonawsGlueAwsglueState,
    catalog_id: &str,
    target: &Relation,
) -> Result<StoredResultSet, Failure> {
    let table = stored_table(store, catalog_id, target)?;
    let names = ddl::relation_columns(table)
        .iter()
        .map(|column| column.name.clone())
        .collect();
    Ok(ddl::single_column_result(COLUMN_NAME_COLUMN, names))
}

/// Report the properties the catalog holds for the table a `SHOW TBLPROPERTIES` names.
///
/// One row per property, as the property and the value the catalog records for it, in name
/// order — the catalog holds a table's properties as a mapping, so the order a listing reports
/// them in is the one order every reader sees. A statement that NAMES one property answers
/// that property's value alone, which is what the single-property form of the statement asks
/// for.
pub fn show_table_properties(
    store: &glue_state::ComAmazonawsGlueAwsglueState,
    catalog_id: &str,
    target: &Relation,
    property: Option<&str>,
) -> Result<StoredResultSet, Failure> {
    let table = stored_table(store, catalog_id, target)?;
    let held = table_properties(table);
    if let Some(named) = property {
        let value = held
            .iter()
            .find(|(name, _)| name == named)
            .map(|(_, value)| value.clone());
        return Ok(ddl::single_column_result(
            PROPERTY_COLUMNS[1],
            vec![value.unwrap_or_else(|| property_absent(&table.name, named))],
        ));
    }
    let rows = held
        .into_iter()
        .map(|(name, value)| vec![name, value])
        .collect();
    Ok(result_set(&PROPERTY_COLUMNS, rows))
}

/// What the Hive DDL engine answers for a property the table does not carry: the sentence it
/// writes in place of a value, naming the table and the property asked for.
fn property_absent(table: &str, property: &str) -> String {
    format!("Table {table} does not have property: {property}")
}

/// Report the statement the table a `SHOW CREATE TABLE` names would be defined by.
///
/// The statement "analyzes an existing table to generate the query that created it": the
/// DDL that would register the entry the catalog now holds — its columns, its partition keys,
/// the SerDe and the storage formats it is read with, where its data lives and the properties
/// it carries — as the LINES of that statement, one row per line, which is how the Hive DDL
/// engine answers it.
pub fn show_create_table(
    store: &glue_state::ComAmazonawsGlueAwsglueState,
    catalog_id: &str,
    target: &Relation,
) -> Result<StoredResultSet, Failure> {
    let table = stored_table(store, catalog_id, target)?;
    Ok(ddl::single_column_result(
        CREATE_TABLE_COLUMN,
        definition_lines(table),
    ))
}

/// The lines of the statement one stored entry would be defined by; see
/// [`show_create_table`].
fn definition_lines(table: &glue_state::TableEntry) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    // A table whose data lives outside the catalog is defined as an EXTERNAL table, which is
    // what its entry's own type says it is.
    let external = table
        .table_type
        .as_deref()
        .is_some_and(|table_type| table_type == ddl::TABLE_TYPE_EXTERNAL);
    let defines = if external {
        "CREATE EXTERNAL TABLE"
    } else {
        "CREATE TABLE"
    };
    lines.push(format!(
        "{defines} {}.{}(",
        quoted(&table.database_name),
        quoted(&table.name)
    ));
    let columns = ddl::table_columns(table);
    let last = columns.len().saturating_sub(1);
    for (position, column) in columns.iter().enumerate() {
        let close = if position == last { ")" } else { "," };
        lines.push(format!(
            "  {} {}{}{close}",
            quoted(&column.name),
            column.data_type,
            column
                .comment
                .as_deref()
                .map(|comment| format!(" COMMENT '{comment}'"))
                .unwrap_or_default()
        ));
    }
    // A table that declares no column at all still opens its declaration list, so the list is
    // closed where no column closed it.
    if columns.is_empty() {
        lines.push(")".to_string());
    }
    let keys = ddl::partition_key_columns(table);
    if !keys.is_empty() {
        lines.push("PARTITIONED BY (".to_string());
        let last = keys.len().saturating_sub(1);
        for (position, key) in keys.iter().enumerate() {
            let close = if position == last { ")" } else { "," };
            lines.push(format!("  {} {}{close}", quoted(&key.name), key.data_type));
        }
    }
    let storage = table.storage_descriptor.as_ref();
    let serde = storage.and_then(|storage| storage.serde_info.as_ref());
    if let Some(library) = serde.and_then(|serde| serde.serialization_library.as_deref()) {
        lines.push("ROW FORMAT SERDE".to_string());
        lines.push(format!("  '{library}'"));
    }
    let serde_parameters = sorted(serde.and_then(|serde| serde.parameters.as_ref()));
    if !serde_parameters.is_empty() {
        lines.push("WITH SERDEPROPERTIES (".to_string());
        lines.extend(property_lines(&serde_parameters));
    }
    let formats = storage.map(|storage| {
        (
            storage.input_format.as_deref().unwrap_or_default(),
            storage.output_format.as_deref().unwrap_or_default(),
        )
    });
    if let Some((input, output)) = formats.filter(|(input, output)| {
        !input.is_empty() && !output.is_empty()
    }) {
        lines.push("STORED AS INPUTFORMAT".to_string());
        lines.push(format!("  '{input}'"));
        lines.push("OUTPUTFORMAT".to_string());
        lines.push(format!("  '{output}'"));
    }
    if let Some(location) = storage
        .and_then(|storage| storage.location.as_deref())
        .filter(|location| !location.is_empty())
    {
        lines.push("LOCATION".to_string());
        lines.push(format!("  '{location}'"));
    }
    let properties = table_properties(table);
    if !properties.is_empty() {
        lines.push("TBLPROPERTIES (".to_string());
        lines.extend(property_lines(&properties));
    }
    lines
}

/// The lines one property list is written as: one property per line, the last closing the
/// list.
fn property_lines(properties: &[(String, String)]) -> Vec<String> {
    let last = properties.len().saturating_sub(1);
    properties
        .iter()
        .enumerate()
        .map(|(position, (name, value))| {
            let close = if position == last { ")" } else { "," };
            format!("  '{name}'='{value}'{close}")
        })
        .collect()
}

/// The properties the catalog holds for one table, in name order; see
/// [`show_table_properties`].
fn table_properties(table: &glue_state::TableEntry) -> Vec<(String, String)> {
    sorted(table.parameters.as_ref())
}

/// The entries of one stored parameter mapping, in name order.
fn sorted(
    parameters: Option<&::std::collections::HashMap<String, String>>,
) -> Vec<(String, String)> {
    let mut entries: Vec<(String, String)> = parameters
        .map(|parameters| {
            parameters
                .iter()
                .map(|(name, value)| (name.clone(), value.clone()))
                .collect()
        })
        .unwrap_or_default();
    entries.sort();
    entries
}

/// One name as this DDL quotes an identifier.
fn quoted(name: &str) -> String {
    format!("`{name}`")
}

/// One field of a `DESCRIBE` answer, laid out as the Hive DDL engine writes it; see
/// [`DESCRIBE_FIELD_WIDTH`].
fn padded(field: &str) -> String {
    format!("{field:<width$}", width = DESCRIBE_FIELD_WIDTH)
}

/// The stored entry one of these statements reports, or the refusal for a name the catalog
/// holds nothing for — the same refusals every other statement over a relation reports.
fn stored_table<'s>(
    store: &'s glue_state::ComAmazonawsGlueAwsglueState,
    catalog_id: &str,
    target: &Relation,
) -> Result<&'s glue_state::TableEntry, Failure> {
    let Some(database) = store.database_in_any_region(catalog_id, &target.database) else {
        // A database the catalog SERVES without holding a record of it holds no table for
        // these statements to report, exactly as it holds none for `SHOW PARTITIONS`.
        if super::served_without_record(&target.database) {
            return Err(Failure::table_not_found(target));
        }
        return Err(Failure::schema_not_found(target));
    };
    database
        .tables
        .get(&target.table)
        .ok_or_else(|| Failure::table_not_found(target))
}

/// A result set of `columns` character columns, carrying `rows` in order.
///
/// Every statement answered this way is one the HIVE DDL engine performs, so each of its
/// columns is typed in that engine's own names, exactly as the single-column answers beside
/// them are ([`ddl::single_column_result`]).
fn result_set(columns: &[&str], rows: Vec<Vec<String>>) -> StoredResultSet {
    StoredResultSet {
        column_info: columns
            .iter()
            .map(|column| super::super::query_engine::hive_string_column(column))
            .collect(),
        rows: rows
            .into_iter()
            .map(|values| Row {
                data: Some(
                    values
                        .into_iter()
                        .map(|value| Datum {
                            var_char_value: Some(value),
                        })
                        .collect(),
                ),
            })
            .collect(),
    }
}
