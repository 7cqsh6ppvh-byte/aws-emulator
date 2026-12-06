// SPDX-License-Identifier: CC0-1.0

//! The RECORDS behind an entity of the NATIVE Data Catalog: the preview data
//! `GetEntityRecords` reports for a request that names no connection at all.
//!
//! "This API is used to query preview data from a given connection type or from a native
//! Amazon S3 based Glue Data Catalog" (`GetEntityRecords`), and the connection is what names a
//! source OUTSIDE the catalog ("the name of the connection that contains the connection type
//! credentials", `GetEntityRecordsRequest$ConnectionName`, which the model leaves optional) —
//! so a request carrying no value for it asks the catalog itself for the records, and the
//! entity it names is one of the catalog's own TABLES.
//!
//! A table of the catalog lives in a database, so it is addressed by the QUALIFIED two-part
//! name of that pair ([`catalog_entity_name`]) and by nothing else: a value that is not in
//! that form names no table of any database, which is the refusal the read answers before it
//! resolves anything ([`messages::INVALID_CATALOG_ENTITY_NAME`]).
//!
//! The records themselves are the ROWS behind the stored table — the objects under its
//! `StorageDescriptor$Location`, read through the one reading this service makes of a table's
//! data ([`super::table_rows`]) — each rendered as the JSON document the table's own columns
//! make of it. That reading is bounded in every direction a caller can grow, and a location
//! holding nothing is a table of no rows rather than a read that failed.
//!
//! A read: it reports what the catalog's table holds and writes nothing, here or in Amazon S3.

use ::aws_smithy_types::{Document, Number};

use super::*;

/// What separates the two halves of a qualified entity name: the separator the catalog's own
/// qualified names are written with.
const QUALIFIED_NAME_SEPARATOR: char = '.';

/// What a half of a qualified entity name may be quoted with, as the form the service states
/// spells it (`"DatabaseName"."TableName"`): the quoting is what lets a name carrying the
/// separator be ONE half rather than two.
const QUALIFIED_NAME_QUOTE: char = '"';

/// The table of the catalog an entity name addresses: the two halves of its qualified name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogEntityName {
    /// The database half, as the name spells it.
    pub database_name: String,
    /// The table half, as the name spells it.
    pub table_name: String,
}

/// Read `entity_name` as the qualified name of a table of the catalog, or `None` when it is
/// not one.
///
/// Exactly two halves, separated by [`QUALIFIED_NAME_SEPARATOR`], each naming something: one
/// half alone names no database and no table, and three name no pair. A half may be quoted,
/// which is the form the service states, and a quoted half may carry the separator itself.
#[must_use]
pub fn catalog_entity_name(entity_name: &str) -> Option<CatalogEntityName> {
    let (database_name, rest) = qualified_half(entity_name.trim())?;
    let (table_name, rest) = qualified_half(rest.strip_prefix(QUALIFIED_NAME_SEPARATOR)?)?;
    rest.is_empty().then_some(CatalogEntityName {
        database_name,
        table_name,
    })
}

/// One half of a qualified name and the text left after it.
///
/// A quoted half runs to its closing quote and is whatever lies between the two, the
/// separator included; a bare half runs to the next separator and carries no quote at all. A
/// half naming nothing is no half.
fn qualified_half(text: &str) -> Option<(String, &str)> {
    if let Some(quoted) = text.strip_prefix(QUALIFIED_NAME_QUOTE) {
        let end = quoted.find(QUALIFIED_NAME_QUOTE)?;
        let (name, rest) = quoted.split_at(end);
        return (!name.is_empty())
            .then(|| (name.to_string(), &rest[QUALIFIED_NAME_QUOTE.len_utf8()..]));
    }
    let end = text.find(QUALIFIED_NAME_SEPARATOR).unwrap_or(text.len());
    let (name, rest) = text.split_at(end);
    (!name.is_empty() && !name.contains(QUALIFIED_NAME_QUOTE))
        .then(|| (name.to_string(), rest))
}

/// Where the records of ONE catalog entity are, and what the table declares them under.
///
/// Built from the STORED table under the store's guard and then carried out with no guard
/// held, so one read covers the table as it stood when it started — the split every reading
/// of a table's data makes ([`TableDataPlan`]).
#[derive(Debug, Clone)]
pub struct CatalogEntityPlan {
    /// Where the table's data lives and how its objects are laid out.
    pub data: TableDataPlan,
    /// The type the table declares each of its columns with, in the order the plan above
    /// carries the columns.
    pub column_types: Vec<String>,
}

impl CatalogEntityPlan {
    /// The plan of a preview read of `table`.
    #[must_use]
    pub fn of(table: &TableEntry) -> Self {
        Self {
            data: TableDataPlan::of(table),
            column_types: table_column_types(table),
        }
    }
}

/// The type each column of `table` is declared with ("the data type of the column",
/// `Column$Type`), in the order the table declares its columns — which is the order
/// [`table_column_names`] reports the names in, so a column's name and its type are read off
/// the same position. A column declaring no type declares none, and its cells are reported as
/// the text the objects carry them as.
fn table_column_types(table: &TableEntry) -> Vec<String> {
    table
        .storage_descriptor
        .as_ref()
        .and_then(|descriptor| descriptor.columns.as_ref())
        .map(|columns| {
            columns
                .iter()
                .map(|column| column.r#type.clone().unwrap_or_default())
                .collect::<Vec<String>>()
        })
        .unwrap_or_default()
}

/// Why a preview read served from the catalog answered no records at all. The two are told
/// apart because they are about different things: one is about the POSITION the request
/// resumed at, the other about the table's data.
#[derive(Debug, Clone)]
pub enum CatalogRecordsRefusal {
    /// The position the previous segment stopped at is no row of this table, so it names no
    /// position to resume at — which a position this store wrote cannot be.
    PositionIsNoRow,
    /// The table's data is there and this read could not take it. The detail is for this
    /// service's own log, never for the client.
    DataNotRead(String),
}

/// The segment of the catalog table's records `query` asks for.
///
/// Awaited with NO store guard held. `Err` says why there are no records to report, for the
/// caller to answer in the class that condition belongs to; a table whose location holds
/// nothing to read has no rows, which is a segment carrying no record rather than a read that
/// failed.
pub async fn read_catalog_entity_records(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    plan: &CatalogEntityPlan,
    query: &RecordQuery<'_>,
) -> Result<RecordPage, CatalogRecordsRefusal> {
    let rows = match read_table_rows_outcome(ctx, region, &plan.data).await {
        Ok(rows) => rows,
        Err(TableDataUnread::NothingStored(_)) => return Ok(RecordPage::default()),
        Err(TableDataUnread::NotTaken(detail)) => {
            return Err(CatalogRecordsRefusal::DataNotRead(detail))
        }
    };

    // Where this segment resumes: the row the previous one stopped at, as it named that
    // position. The position travels sealed inside a continuation token
    // ([`super::pagination`]), so one naming no row of this table is one no segment wrote.
    let from: usize = match query.after {
        Some(position) => position
            .parse()
            .map_err(|_| CatalogRecordsRefusal::PositionIsNoRow)?,
        None => 0,
    };

    let segment_size = query.segment_size();
    let mut records: Vec<Document> = Vec::new();
    let mut stopped_at = from;
    for (position, row) in rows.rows.iter().enumerate().skip(from) {
        stopped_at = position + 1;
        let record = record_of_row(&rows.columns, &plan.column_types, row);
        // "A filter predicate that you can apply in the query request": read against the
        // WHOLE record, before any projection of it, exactly as a `WHERE` clause is read
        // before a select list.
        if query.filter.is_some_and(|filter| !filter.selects(&record)) {
            continue;
        }
        records.push(record);
        if records.len() >= segment_size {
            break;
        }
        // The walk is this emulator's own work on the request's task, so it hands the runtime
        // back often enough for every other request to land — a filter can leave a long run
        // of rows carrying no record of the answer.
        if stopped_at.is_multiple_of(YIELD_EVERY_ROWS) {
            ::tokio::task::yield_now().await;
        }
    }

    // "A parameter that orders the response preview data": applied to the records of THIS
    // answer and before they are projected, as it is for the records of every other source.
    if let Some(ordering) = query.ordering {
        ordering.order(&mut records);
    }
    Ok(RecordPage {
        records: records
            .into_iter()
            .map(|record| projected(record, query.selected_fields))
            .collect(),
        resume_from: (stopped_at < rows.rows.len()).then(|| stopped_at.to_string()),
    })
}

/// The record ONE row of the table is: the JSON document its columns make of it — one member
/// per column the table declares, under the name the table declares it by, carrying the value
/// that column's cell holds.
fn record_of_row(columns: &[String], column_types: &[String], row: &[Option<String>]) -> Document {
    Document::Object(
        columns
            .iter()
            .enumerate()
            .map(|(position, column)| {
                let declared = column_types
                    .get(position)
                    .map(String::as_str)
                    .unwrap_or_default();
                let cell = row.get(position).and_then(|cell| cell.as_deref());
                (column.clone(), cell_document(cell, declared))
            })
            .collect(),
    )
}

/// The JSON value ONE cell holds, which is the rendering "based on the field type defined by
/// the `DescribeEntity` API" — for an entity of the catalog, the type its table declares the
/// column with, read in Hive type syntax ([`super::base_hive_type`]):
///
/// * an integer type is a JSON number, kept whole so a `bigint` beyond the range a float
///   holds exactly is reported exactly;
/// * a floating-point or fixed-point type is a JSON number;
/// * a boolean type is a JSON boolean, read as that column's cells are read everywhere else
///   in this service ([`super::parse_boolean`]); and
/// * every other declared type — text, a date, a timestamp, binary, a complex type — is the
///   JSON string the cell holds, which is the text the object carries it as.
///
/// A cell the row carries no value for is JSON `null`, and so is one whose text is not a
/// value of the type its column declares: that is how a Hive-style reader resolves a cell it
/// cannot parse as the column's type, which is the reading the statistics of the same column
/// are computed under ([`super::column_statistics_values`]).
fn cell_document(cell: Option<&str>, column_type: &str) -> Document {
    let Some(cell) = cell else {
        return Document::Null;
    };
    match base_hive_type(column_type).as_str() {
        "tinyint" | "smallint" | "int" | "integer" | "bigint" | "long" => whole_number(cell),
        "float" | "double" | "real" | "decimal" | "numeric" => number_document(cell),
        "boolean" => parse_boolean(cell).map_or(Document::Null, Document::Bool),
        _ => Document::String(cell.to_string()),
    }
}

/// The JSON number a cell of an INTEGER column holds: the whole number its text spells, and
/// no value at all for text that spells something else — a cell a reader of that column
/// cannot parse as its type.
fn whole_number(cell: &str) -> Document {
    match number_document(cell) {
        number @ Document::Number(Number::PosInt(_) | Number::NegInt(_)) => number,
        _ => Document::Null,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A qualified entity name is exactly two halves, each naming something; every other
    /// value names no table of the catalog.
    #[test]
    fn a_catalog_entity_is_addressed_by_its_two_part_qualified_name() {
        for (case, entity_name, expected) in [
            ("both halves quoted", r#""sales"."orders""#, ("sales", "orders")),
            ("neither half quoted", "sales.orders", ("sales", "orders")),
            ("only the database quoted", r#""sales".orders"#, ("sales", "orders")),
            ("only the table quoted", r#"sales."orders""#, ("sales", "orders")),
            (
                "a quoted half carrying the separator",
                r#""sales"."orders.2024""#,
                ("sales", "orders.2024"),
            ),
            (
                "whitespace around the whole value",
                r#"  "sales"."orders"  "#,
                ("sales", "orders"),
            ),
            (
                "halves spelled in mixed case",
                r#""Sales"."Orders""#,
                ("Sales", "Orders"),
            ),
        ] {
            assert_eq!(
                catalog_entity_name(entity_name),
                Some(CatalogEntityName {
                    database_name: expected.0.to_string(),
                    table_name: expected.1.to_string(),
                }),
                "case {case}: {entity_name:?} addresses {expected:?}"
            );
        }

        for (case, entity_name) in [
            ("one half alone", "orders"),
            ("one quoted half alone", r#""orders""#),
            ("three halves", "catalog.sales.orders"),
            ("a database naming nothing", ".orders"),
            ("a table naming nothing", "sales."),
            ("nothing at all", ""),
            ("a separator alone", "."),
            ("a quote that never closes", r#""sales.orders"#),
            ("text past the second half", r#""sales"."orders"extra"#),
        ] {
            assert_eq!(
                catalog_entity_name(entity_name),
                None,
                "case {case}: {entity_name:?} addresses no table of the catalog"
            );
        }
    }

    /// A row is the JSON document its table's columns make of it, each cell rendered in the
    /// class the column's declared type names.
    #[test]
    fn a_record_renders_each_cell_by_the_type_its_column_declares() {
        let columns: Vec<String> = [
            "id", "total", "owed", "rate", "priced", "open", "placed", "payload", "missing",
            "untyped", "bad_number", "bad_truth",
        ]
        .iter()
        .map(|column| (*column).to_string())
        .collect();
        // The declared types are Hive type syntax, the syntax `Column$Type` carries.
        let column_types: Vec<String> = [
            "string",
            "bigint",
            "int",
            "double",
            "decimal(10,2)",
            "boolean",
            "timestamp",
            "binary",
            "string",
            "",
            "bigint",
            "boolean",
        ]
        .iter()
        .map(|declared| (*declared).to_string())
        .collect();
        let row: Vec<Option<String>> = [
            Some("a-1"),
            Some("9007199254740993"),
            Some("-7"),
            Some("1.5"),
            Some("12.25"),
            Some("TRUE"),
            Some("2024-01-02 03:04:05"),
            Some("AQID"),
            None,
            Some("as written"),
            Some("not a number"),
            Some("perhaps"),
        ]
        .iter()
        .map(|cell| cell.map(str::to_string))
        .collect();

        let Document::Object(record) = record_of_row(&columns, &column_types, &row) else {
            panic!("a record is a JSON object");
        };
        for (member, expected) in [
            ("id", Document::String("a-1".to_string())),
            (
                "total",
                Document::Number(Number::PosInt(9_007_199_254_740_993)),
            ),
            ("owed", Document::Number(Number::NegInt(-7))),
            ("rate", Document::Number(Number::Float(1.5))),
            ("priced", Document::Number(Number::Float(12.25))),
            ("open", Document::Bool(true)),
            (
                "placed",
                Document::String("2024-01-02 03:04:05".to_string()),
            ),
            ("payload", Document::String("AQID".to_string())),
            ("missing", Document::Null),
            ("untyped", Document::String("as written".to_string())),
            ("bad_number", Document::Null),
            ("bad_truth", Document::Null),
        ] {
            assert_eq!(
                record.get(member),
                Some(&expected),
                "case {member}: expected the value the column's type names, got {:?}",
                record.get(member)
            );
        }
    }
}
