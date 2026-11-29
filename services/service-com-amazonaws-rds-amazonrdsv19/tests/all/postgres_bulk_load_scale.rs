// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the SCALE of the PostgreSQL bulk-load path a DB instance's engine
//! endpoint serves: `COPY <table> FROM STDIN`, the `COPY … TO STDOUT` that streams the same
//! rows back, and the refusal that stops a load on a datum its column cannot read.
//!
//! The rule under test: a bulk load is ONE statement carrying however many records the
//! client streamed, so what it costs is a row's work per record rather than a statement's —
//! a load of many thousands of records completes, loads every one of them byte for byte, and
//! is refused and rolled back whole exactly as a load of two is. Each case below is driven
//! through a real client session on the published endpoint, and every value asserted is read
//! back out of the engine (its own `count`, `md5`, `sum` and `pg_relation_size`), so nothing
//! is checked against the test's own copy of what it sent except the digest the engine
//! computes over the rows it stored.
//!
//! The table spans what the rule generalises over: the COUNT of records one load carries —
//! one record, a thousand, and the tens of thousands a loader streams — and WHERE in the
//! stream the load stops, which is the line the refusal names.

use crate::db_instance_engine_endpoint::{
    available_instance, master_session, must_run, PostgresSession,
};
use crate::db_instances::emulator;

/// One bulk load the rules below are replayed against: how many records it streams, and
/// which 1-based line of the stream carries the datum the refused load stops on.
struct LoadCase {
    case: &'static str,
    records: usize,
    stops_on: usize,
}

const LOAD_CASES: &[LoadCase] = &[
    LoadCase {
        case: "a load of one record",
        records: 1,
        stops_on: 1,
    },
    LoadCase {
        case: "a load of a thousand records",
        records: 1_000,
        stops_on: 500,
    },
    // The scale a loader streams: tens of thousands of records in one statement, which is
    // what the per-record cost of the load has to stay in proportion to.
    LoadCase {
        case: "a load of fifty thousand records",
        records: 50_000,
        stops_on: 25_000,
    },
];

/// The columns every table below declares: one of each class whose text form has to parse,
/// and a nullable column, which is what the text format's `\N` is stored into.
const COLUMNS: &str =
    "(id int PRIMARY KEY, label text NOT NULL, amount numeric(12,4) NOT NULL, tag text)";

/// The exact decimal the record `id` carries, with the four fractional digits its column
/// declares.
fn amount_of(id: usize) -> String {
    format!("{id}.2500")
}

/// Whether the record `id` carries the text format's NULL sentinel in its `tag` column:
/// every third record, so each load carries both kinds of field.
fn tag_is_null(id: usize) -> bool {
    id.is_multiple_of(3)
}

/// The copy data of a load of `records` records, with the datum at line `malformed` replaced
/// by a value its column cannot read when `malformed` is `Some`.
///
/// One row per line, the fields separated by tabs and `\N` for a NULL — `COPY`'s own text
/// format, as a client's driver streams it.
fn copy_data(records: usize, malformed: Option<usize>) -> String {
    let mut data = String::new();
    for id in 1..=records {
        let amount = match malformed {
            Some(line) if line == id => "not-a-number".to_string(),
            _ => amount_of(id),
        };
        let tag = match tag_is_null(id) {
            true => "\\N".to_string(),
            false => format!("tag-{id}"),
        };
        data.push_str(&format!("{id}\tlabel-{id}\t{amount}\t{tag}\n"));
    }
    data
}

/// The digest the ENGINE computes over the rows `table` holds, in id order: every field of
/// every row concatenated into one text value and hashed by the engine's own `md5`, which is
/// how a loader verifies what it loaded without reading the rows back.
async fn digest_of(case: &str, session: &mut PostgresSession, table: &str) -> String {
    let read = session
        .query(&format!(
            "SELECT md5(string_agg(id::text || label || amount::text || coalesce(tag, ''), \
             ',' ORDER BY id)) FROM {table}"
        ))
        .await
        .unwrap_or_else(|refusal| {
            panic!("case {case:?}: the digest over {table} must be served, got {refusal:?}")
        });
    read.only()
        .unwrap_or_else(|| panic!("case {case:?}: the digest must be one value, got {read:?}"))
        .to_string()
}

/// The one value `sql` answers with, asserted served.
async fn value(case: &str, session: &mut PostgresSession, sql: &str) -> String {
    let read = session.query(sql).await.unwrap_or_else(|refusal| {
        panic!("case {case:?}: {sql:?} must be served, got {refusal:?}")
    });
    read.only()
        .unwrap_or_else(|| panic!("case {case:?}: {sql:?} must answer one value, got {read:?}"))
        .to_string()
}

/// The digest of the records the test STREAMED, computed the way the engine computes its own
/// over the rows it stored: the same concatenation, over the values the stream carried.
fn streamed_digest(records: usize) -> String {
    let joined = (1..=records)
        .map(|id| {
            let tag = match tag_is_null(id) {
                true => String::new(),
                false => format!("tag-{id}"),
            };
            format!("{id}label-{id}{}{tag}", amount_of(id))
        })
        .collect::<Vec<_>>()
        .join(",");
    ::hex::encode(<::md5::Md5 as ::md5::Digest>::digest(joined.as_bytes()))
}

/// The sum of every record's `amount`, as the exact decimal the column's scale keeps: each
/// record contributes `id` and the four fractional digits [`amount_of`] gives it, so the
/// total is the sum of the ids plus a quarter per record, written at that scale.
fn streamed_sum(records: usize) -> String {
    // In ten-thousandths, the unit the column's scale counts in, so the digits are exact.
    let total = records * (records + 1) / 2 * 10_000 + records * 2_500;
    format!("{}.{:04}", total / 10_000, total % 10_000)
}

#[tokio::test]
async fn a_bulk_load_of_many_records_loads_every_one_of_them() {
    let router = emulator();
    let (address, port) = available_instance(&router, "emu-copyscale-many", "postgres", &[]).await;
    let mut session = master_session("a bulk load of many records", &address, port).await;

    for row in LOAD_CASES {
        let table = format!("loaded_{}", row.records);
        must_run(
            row.case,
            &mut session,
            &format!("CREATE TABLE {table} {COLUMNS}"),
        )
        .await;
        session
            .copy_in(
                &format!("COPY {table} FROM STDIN WITH (FORMAT text)"),
                &copy_data(row.records, None),
            )
            .await
            .unwrap_or_else(|refusal| {
                panic!("case {:?}: the load must be accepted, got {refusal:?}", row.case)
            });

        // Every record the client streamed is a row the table holds, and the digest the
        // ENGINE computes over those rows is the digest of the values that were streamed:
        // the load is byte-exact, not approximate.
        let counted = value(row.case, &mut session, &format!("SELECT count(*) FROM {table}")).await;
        assert_eq!(
            counted,
            row.records.to_string(),
            "case {:?}: expected every streamed record to be a row, got {counted}",
            row.case
        );
        let digest = digest_of(row.case, &mut session, &table).await;
        assert_eq!(
            digest,
            streamed_digest(row.records),
            "case {:?}: the digest over the stored rows must be the digest of the streamed \
             values, got {digest}",
            row.case
        );
        // The exact decimal round-trips: the total carries the column's own scale and is
        // computed on the digits, not on a binary approximation of them.
        let summed = value(
            row.case,
            &mut session,
            &format!("SELECT sum(amount) FROM {table}"),
        )
        .await;
        assert_eq!(
            summed,
            streamed_sum(row.records),
            "case {:?}: expected the exact total of the loaded decimals, got {summed}",
            row.case
        );
        // The text format's `\N` is stored as SQL NULL, which is what a client asking for
        // the rows that carry no tag counts.
        let nulls = value(
            row.case,
            &mut session,
            &format!("SELECT count(*) FROM {table} WHERE tag IS NULL"),
        )
        .await;
        let expected_nulls = (1..=row.records).filter(|id| tag_is_null(*id)).count();
        assert_eq!(
            nulls,
            expected_nulls.to_string(),
            "case {:?}: expected {expected_nulls} rows whose tag is NULL, got {nulls}",
            row.case
        );
        // The rows are storage the relation occupies, which the engine reports from the rows
        // it holds rather than from the statement that put them there.
        let size = value(
            row.case,
            &mut session,
            &format!("SELECT pg_relation_size('{table}')"),
        )
        .await;
        assert!(
            size.parse::<i64>().unwrap_or_default() > 0,
            "case {:?}: a relation holding rows must occupy storage, got {size}",
            row.case
        );
    }
}

#[tokio::test]
async fn the_rows_a_load_streamed_in_stream_back_out_and_re_import() {
    let router = emulator();
    let (address, port) = available_instance(&router, "emu-copyscale-out", "postgres", &[]).await;
    let mut session = master_session("a copy out of a loaded table", &address, port).await;

    for row in LOAD_CASES {
        let source = format!("source_{}", row.records);
        let target = format!("target_{}", row.records);
        for table in [&source, &target] {
            must_run(
                row.case,
                &mut session,
                &format!("CREATE TABLE {table} {COLUMNS}"),
            )
            .await;
        }
        session
            .copy_in(
                &format!("COPY {source} FROM STDIN WITH (FORMAT text)"),
                &copy_data(row.records, None),
            )
            .await
            .unwrap_or_else(|refusal| {
                panic!("case {:?}: the load must be accepted, got {refusal:?}", row.case)
            });

        // The BINARY stream opens with PostgreSQL's own signature, and it carries every row
        // the table holds however many that is.
        let streamed = session
            .copy_out_bytes(&format!("COPY {source} TO STDOUT WITH (FORMAT binary)"))
            .await
            .unwrap_or_else(|refusal| {
                panic!("case {:?}: the copy out must be served, got {refusal:?}", row.case)
            });
        assert!(
            streamed.starts_with(b"PGCOPY\n\xff\r\n\0"),
            "case {:?}: the binary stream must open with PostgreSQL's own signature, got {:?}",
            row.case,
            &streamed[..streamed.len().min(16)]
        );
        // And it RE-IMPORTS losslessly: the digest the engine computes over the re-imported
        // rows is the digest it computes over the rows the stream came from.
        session
            .copy_in_bytes(
                &format!("COPY {target} FROM STDIN WITH (FORMAT binary)"),
                streamed.as_slice(),
            )
            .await
            .unwrap_or_else(|refusal| {
                panic!(
                    "case {:?}: the binary load must be accepted, got {refusal:?}",
                    row.case
                )
            });
        let loaded = digest_of(row.case, &mut session, &target).await;
        let original = digest_of(row.case, &mut session, &source).await;
        assert_eq!(
            loaded, original,
            "case {:?}: the rows a binary copy re-imported must be the rows it streamed, \
             got {loaded} against {original}",
            row.case
        );
    }
}

#[tokio::test]
async fn one_malformed_datum_anywhere_in_the_stream_loads_nothing() {
    let router = emulator();
    let (address, port) = available_instance(&router, "emu-copyscale-stop", "postgres", &[]).await;
    let mut session = master_session("a refused bulk load", &address, port).await;

    for row in LOAD_CASES {
        let table = format!("refused_{}", row.records);
        must_run(
            row.case,
            &mut session,
            &format!("CREATE TABLE {table} {COLUMNS}"),
        )
        .await;
        let refusal = session
            .copy_in(
                &format!("COPY {table} FROM STDIN WITH (FORMAT text)"),
                &copy_data(row.records, Some(row.stops_on)),
            )
            .await
            .expect_err(&format!(
                "case {:?}: a datum the column cannot read must be refused",
                row.case
            ));
        assert_eq!(
            (
                refusal.code.as_str(),
                refusal.message.as_str(),
                session.last_refusal_context.as_deref(),
            ),
            (
                "22P02",
                "invalid input syntax for type numeric: \"not-a-number\"",
                Some(
                    format!(
                        "COPY {table}, line {}, column amount: \"not-a-number\"",
                        row.stops_on
                    )
                    .as_str()
                ),
            ),
            "case {:?}: expected PostgreSQL's input-syntax refusal and the place the load \
             stopped, got {refusal:?} at {:?}",
            row.case,
            session.last_refusal_context
        );
        // "COPY stops operation at the first error": the records BEFORE the malformed one
        // are rolled back with it, however many of them the stream had already carried, so
        // the table holds no row at all.
        let counted = value(row.case, &mut session, &format!("SELECT count(*) FROM {table}")).await;
        assert_eq!(
            counted, "0",
            "case {:?}: a refused load must leave no row behind, got {counted}",
            row.case
        );

        // The identical stream with that record repaired then loads every record.
        session
            .copy_in(
                &format!("COPY {table} FROM STDIN WITH (FORMAT text)"),
                &copy_data(row.records, None),
            )
            .await
            .unwrap_or_else(|refusal| {
                panic!(
                    "case {:?}: the repaired stream must be accepted, got {refusal:?}",
                    row.case
                )
            });
        let reloaded = value(row.case, &mut session, &format!("SELECT count(*) FROM {table}")).await;
        assert_eq!(
            reloaded,
            row.records.to_string(),
            "case {:?}: the repaired load must hold every record, got {reloaded}",
            row.case
        );
    }
}
