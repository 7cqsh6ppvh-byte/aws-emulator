// SPDX-License-Identifier: CC0-1.0

//! The EXACT values of a DB cluster's columns, read back through BOTH of that cluster's doors.
//!
//! RULE: a DB cluster is one database behind several doors, so a value written through one door
//! is the value every door reports. A column declared with an exact type holds the digits that
//! were written for it — PostgreSQL's `numeric(p, s)` and MySQL's `DECIMAL(p, s)` are exact
//! fixed-point types, and MySQL's `BIGINT UNSIGNED` is an exact whole number up to
//! 18446744073709551615 — and a byte-string column holds the bytes that were written for it, so
//! a native session and the RDS Data API report the same number and the same bytes for the same
//! row. Where the API's own `Field` union has no member wide enough for the value a column
//! holds (a whole number past a 64-bit SIGNED integer, which is what `longValue` carries), the
//! Data API call is REFUSED as the modelled `DatabaseErrorException` rather than answered with a
//! different number.
//!
//! The rows span what the rule generalises over: both engine families a cluster's Data API door
//! serves, a value inside a double's mantissa and one past it, a scaled decimal and an
//! arbitrary-precision one, an unsigned whole number inside and outside the signed range the
//! API's member carries, and a byte string of bytes that are no text at all.
//!
//! Sources: the `ExecuteStatement` model (`Field`'s members, `DatabaseErrorException`, HTTP
//! 400), PostgreSQL's "Numeric Types" and the MySQL Reference Manual's "Fixed-Point Types
//! (Exact Value)", "Integer Types (Exact Value)" and "The BLOB and TEXT Types".

use serde_json::json;

use crate::cluster_data_api_and_engine_surfaces::{
    available_cluster, data_api, emulator, execute, Cluster, Row, Wire,
};
use crate::db_instance_engine_endpoint::{mysql_login, postgres_login, Transport};

/// The Aurora PostgreSQL cluster whose columns this suite writes natively and reads through
/// both doors.
const POSTGRES: Row = Row {
    case: "an Aurora PostgreSQL cluster",
    identifier: "emu-exact-surfaces-pg",
    engine: "aurora-postgresql",
    master_username: "pgadmin",
    database: "appdb",
    wire: Wire::Postgres,
    catalog_query: "SELECT count(*) FROM pg_class",
};

/// The same cluster family, with the full row of typed columns the Data API has to report each
/// member of: its own cluster, so the two tests stand up independently.
const POSTGRES_TYPED: Row = Row {
    case: "an Aurora PostgreSQL cluster of typed columns",
    identifier: "emu-exact-surfaces-pg-typed",
    engine: "aurora-postgresql",
    master_username: "pgadmin",
    database: "appdb",
    wire: Wire::Postgres,
    catalog_query: "SELECT count(*) FROM pg_class",
};

/// ... the same again for the row written through the Data API's own door, with its values
/// bound as parameters.
const POSTGRES_PARAMETERS: Row = Row {
    case: "an Aurora PostgreSQL cluster written through both doors",
    identifier: "emu-exact-surfaces-pg-bound",
    engine: "aurora-postgresql",
    master_username: "pgadmin",
    database: "appdb",
    wire: Wire::Postgres,
    catalog_query: "SELECT count(*) FROM pg_class",
};

/// ... and the Aurora MySQL one.
const MYSQL: Row = Row {
    case: "an Aurora MySQL cluster",
    identifier: "emu-exact-surfaces-mysql",
    engine: "aurora-mysql",
    master_username: "myadmin",
    database: "shopdb",
    wire: Wire::MySql,
    catalog_query: "SELECT count(*) FROM information_schema.SCHEMATA",
};

/// Run `sql` on the cluster's own engine endpoint and answer with the values of its rows, as
/// the wire carried them.
async fn on_the_engine(row: &Row, cluster: &Cluster, sql: &str) -> Vec<Vec<Option<String>>> {
    match row.wire {
        Wire::Postgres => {
            let mut session = postgres_login(
                &cluster.address,
                cluster.port,
                Transport::Tls,
                row.master_username,
                &cluster.password,
                Some(row.database),
            )
            .await
            .unwrap_or_else(|refusal| {
                panic!("case {:?}: the master user must be admitted, got {refusal:?}", row.case)
            });
            session
                .query(sql)
                .await
                .unwrap_or_else(|refusal| {
                    panic!("case {:?}: {sql:?} must run, got {refusal:?}", row.case)
                })
                .rows
        }
        Wire::MySql => {
            let mut session = mysql_login(
                &cluster.address,
                cluster.port,
                Transport::Plaintext,
                row.master_username,
                &cluster.password,
                Some(row.database),
            )
            .await
            .unwrap_or_else(|refusal| {
                panic!("case {:?}: the master user must be admitted, got {refusal:?}", row.case)
            });
            session
                .query(sql)
                .await
                .unwrap_or_else(|refusal| {
                    panic!("case {:?}: {sql:?} must run, got {refusal:?}", row.case)
                })
                .rows
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn both_doors_report_the_exact_value_a_scaled_decimal_column_holds() {
    let router = emulator();
    let row = &POSTGRES;
    let cluster = available_cluster(&router, row).await;
    on_the_engine(
        row,
        &cluster,
        "CREATE TABLE ledger (id integer PRIMARY KEY, scaled numeric(20,5), \
         free numeric, note text)",
    )
    .await;
    on_the_engine(
        row,
        &cluster,
        "INSERT INTO ledger (id, scaled, free, note) VALUES \
         (1, 123456789012345.12345, 0.12345678901234567890123, NULL), \
         (2, -0.00001, 42, 'kept')",
    )
    .await;

    // The engine's own wire: the digits that were written.
    let natively = on_the_engine(row, &cluster, "SELECT scaled, free FROM ledger ORDER BY id").await;
    assert_eq!(
        natively,
        vec![
            vec![
                Some("123456789012345.12345".to_string()),
                Some("0.12345678901234567890123".to_string()),
            ],
            vec![Some("-0.00001".to_string()), Some("42".to_string())],
        ],
        "a native session must read the digits that were written, got {natively:?}"
    );

    // And the Data API's door, which carries an exact number in the `stringValue` member — the
    // same digits, because it is the same row of the same database.
    let answered = execute(
        &router,
        row.case,
        &cluster,
        row.database,
        "SELECT id, scaled, free, note FROM ledger ORDER BY id",
        None,
    )
    .await;
    assert_eq!(
        answered["records"],
        json!([
            [
                { "longValue": 1 },
                { "stringValue": "123456789012345.12345" },
                { "stringValue": "0.12345678901234567890123" },
                { "isNull": true },
            ],
            [
                { "longValue": 2 },
                { "stringValue": "-0.00001" },
                { "stringValue": "42" },
                { "stringValue": "kept" },
            ],
        ]),
        "the Data API must carry each value in the member its column's type names, got \
         {answered}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn every_typed_column_of_a_natively_written_row_reaches_the_data_api_as_its_own_member() {
    let router = emulator();
    let row = &POSTGRES_TYPED;
    let cluster = available_cluster(&router, row).await;
    on_the_engine(row, &cluster, "SET TIME ZONE 'UTC'").await;
    on_the_engine(
        row,
        &cluster,
        "CREATE TABLE typed (id INT PRIMARY KEY, big BIGINT, dec NUMERIC(20,5), \
         flag BOOLEAN, ts TIMESTAMPTZ, doc JSONB, note TEXT)",
    )
    .await;
    on_the_engine(
        row,
        &cluster,
        "INSERT INTO typed (id, big, dec, flag, ts, doc, note) VALUES \
         (1, 9007199254740993, 123456789012345.12345, true, \
         '2026-10-23T12:34:56.789+00:00'::timestamptz, '{\"k\":[1,2],\"s\":\"x\"}'::jsonb, NULL)",
    )
    .await;

    let answered = execute(
        &router,
        row.case,
        &cluster,
        row.database,
        "SELECT id, big, dec, flag, ts, doc, note FROM typed WHERE id = 1",
        None,
    )
    .await;
    assert_eq!(
        answered["records"],
        json!([[
            { "longValue": 1 },
            { "longValue": 9_007_199_254_740_993_i64 },
            { "stringValue": "123456789012345.12345" },
            { "booleanValue": true },
            { "stringValue": "2026-10-23 12:34:56.789" },
            { "stringValue": "{\"k\":[1,2],\"s\":\"x\"}" },
            { "isNull": true },
        ]]),
        "each column of the row must reach the Data API in the member its type names, got \
         {answered}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_row_written_through_the_data_api_is_read_back_the_same_way_by_both_doors() {
    let router = emulator();
    let row = &POSTGRES_PARAMETERS;
    let cluster = available_cluster(&router, row).await;
    on_the_engine(row, &cluster, "SET TIME ZONE 'UTC'").await;
    on_the_engine(
        row,
        &cluster,
        "CREATE TABLE typed (id INT PRIMARY KEY, big BIGINT, dec NUMERIC(20,5), \
         flag BOOLEAN, ts TIMESTAMPTZ, doc JSONB, note TEXT)",
    )
    .await;
    // Row 1 through the engine's own wire, with the values a client writes in the statement.
    on_the_engine(
        row,
        &cluster,
        "INSERT INTO typed (id, big, dec, flag, ts, doc, note) VALUES \
         (1, 9007199254740993, 123456789012345.12345, true, \
         '2026-10-23T12:34:56.789+00:00'::timestamptz, '{\"k\":[1,2],\"s\":\"x\"}'::jsonb, NULL)",
    )
    .await;
    // ... and row 2 through the Data API's door, with each value BOUND as a parameter under
    // the type hint the model names for it.
    let (status, written) = data_api(
        &router,
        "/Execute",
        json!({
            "resourceArn": cluster.arn,
            "secretArn": cluster.secret_arn,
            "database": row.database,
            "sql": "INSERT INTO typed (id, big, dec, flag, ts, doc, note) \
                    VALUES (:id, :big, :dec, :flag, :ts, :doc, :note)",
            "parameters": [
                { "name": "id", "value": { "longValue": 2 } },
                { "name": "big", "value": { "longValue": -9_007_199_254_740_993_i64 } },
                { "name": "dec", "value": { "stringValue": "-0.00001" }, "typeHint": "DECIMAL" },
                { "name": "flag", "value": { "booleanValue": false } },
                {
                    "name": "ts",
                    "value": { "stringValue": "2001-02-03 04:05:06.789" },
                    "typeHint": "TIMESTAMP",
                },
                { "name": "doc", "value": { "stringValue": "{\"a\":null}" }, "typeHint": "JSON" },
                { "name": "note", "value": { "isNull": true } },
            ],
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "the Data API must write the parameterised row, got {status} {written}"
    );

    // The engine's own wire reads both rows as they were written.
    let natively = on_the_engine(
        row,
        &cluster,
        "SELECT id, big, dec, flag FROM typed ORDER BY id",
    )
    .await;
    assert_eq!(
        natively,
        vec![
            vec![
                Some("1".to_string()),
                Some("9007199254740993".to_string()),
                Some("123456789012345.12345".to_string()),
                Some("t".to_string()),
            ],
            vec![
                Some("2".to_string()),
                Some("-9007199254740993".to_string()),
                Some("-0.00001".to_string()),
                Some("f".to_string()),
            ],
        ],
        "a native session must read both rows as written, got {natively:?}"
    );

    // And so does the Data API's, in the member each column's type names.
    let answered = execute(
        &router,
        row.case,
        &cluster,
        row.database,
        "SELECT id, big, dec, flag, ts, doc, note FROM typed ORDER BY id",
        None,
    )
    .await;
    assert_eq!(
        answered["records"],
        json!([
            [
                { "longValue": 1 },
                { "longValue": 9_007_199_254_740_993_i64 },
                { "stringValue": "123456789012345.12345" },
                { "booleanValue": true },
                { "stringValue": "2026-10-23 12:34:56.789" },
                { "stringValue": "{\"k\":[1,2],\"s\":\"x\"}" },
                { "isNull": true },
            ],
            [
                { "longValue": 2 },
                { "longValue": -9_007_199_254_740_993_i64 },
                { "stringValue": "-0.00001" },
                { "booleanValue": false },
                { "stringValue": "2001-02-03 04:05:06.789" },
                { "stringValue": "{\"a\":null}" },
                { "isNull": true },
            ],
        ]),
        "both rows must reach the Data API in the members their types name, got {answered}"
    );

    // ... and the same row written with every value BOUND to the statement on the native wire,
    // which is how a driver sends a typed value: each column still reaches the Data API in its
    // own member.
    let mut session = postgres_login(
        &cluster.address,
        cluster.port,
        Transport::Tls,
        row.master_username,
        &cluster.password,
        Some(row.database),
    )
    .await
    .expect("the master user must be admitted");
    session
        .query_with_params(
            "INSERT INTO typed (id, big, dec, flag, ts, doc, note) \
             VALUES ($1, $2, $3, $4, $5, $6, $7)",
            &[
                "3",
                "9007199254740993",
                "123456789012345.12345",
                "t",
                "2026-10-23 12:34:56.789+00",
                "{\"k\":[1,2],\"s\":\"x\"}",
                "",
            ],
        )
        .await
        .expect("the bound row must be written");
    let answered = execute(
        &router,
        row.case,
        &cluster,
        row.database,
        "SELECT id, big, dec, flag, ts, doc FROM typed WHERE id = 3",
        None,
    )
    .await;
    assert_eq!(
        answered["records"],
        json!([[
            { "longValue": 3 },
            { "longValue": 9_007_199_254_740_993_i64 },
            { "stringValue": "123456789012345.12345" },
            { "booleanValue": true },
            { "stringValue": "2026-10-23 12:34:56.789" },
            { "stringValue": "{\"k\":[1,2],\"s\":\"x\"}" },
        ]]),
        "a bound value must reach the Data API in the member its column's type names, got \
         {answered}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn both_doors_report_an_unsigned_whole_number_and_a_byte_string_as_written() {
    let router = emulator();
    let row = &MYSQL;
    let cluster = available_cluster(&router, row).await;
    on_the_engine(
        row,
        &cluster,
        "CREATE TABLE readings (id INT PRIMARY KEY, big_val BIGINT UNSIGNED, \
         dec_val DECIMAL(38,9), blob_col BLOB, note_val VARCHAR(64)) ENGINE=InnoDB",
    )
    .await;
    on_the_engine(
        row,
        &cluster,
        "INSERT INTO readings (id, big_val, dec_val, note_val) VALUES \
         (1, 18446744073709551615, 12345678901234567890123456789.123456789, NULL), \
         (2, 9007199254740993, -0.000000001, 'kept')",
    )
    .await;

    // The engine's own wire, which reports both as written.
    let natively = on_the_engine(
        row,
        &cluster,
        "SELECT big_val, dec_val FROM readings ORDER BY id",
    )
    .await;
    assert_eq!(
        natively,
        vec![
            vec![
                Some("18446744073709551615".to_string()),
                Some("12345678901234567890123456789.123456789".to_string()),
            ],
            vec![
                Some("9007199254740993".to_string()),
                Some("-0.000000001".to_string()),
            ],
        ],
        "a native session must read the numbers that were written, got {natively:?}"
    );

    // The Data API door reports the decimal exactly, and the unsigned whole number inside the
    // signed range its `longValue` member carries as that member.
    let answered = execute(
        &router,
        row.case,
        &cluster,
        row.database,
        "SELECT id, big_val, dec_val, note_val FROM readings WHERE id = 2",
        None,
    )
    .await;
    assert_eq!(
        answered["records"],
        json!([[
            { "longValue": 2 },
            { "longValue": 9_007_199_254_740_993_i64 },
            { "stringValue": "-0.000000001" },
            { "stringValue": "kept" },
        ]]),
        "the Data API must carry each value in the member its column's type names, got \
         {answered}"
    );

    // ... and REFUSES the row whose unsigned value no `longValue` can carry, in the words the
    // service words that condition with.
    let (status, refused) = data_api(
        &router,
        "/Execute",
        json!({
            "resourceArn": cluster.arn,
            "secretArn": cluster.secret_arn,
            "database": row.database,
            "sql": "SELECT big_val FROM readings WHERE id = 1",
        }),
    )
    .await;
    assert_eq!(
        status, 400,
        "a value outside the range of the member that carries it must be refused, got \
         {status} {refused}"
    );
    assert_eq!(
        refused["message"].as_str(),
        Some(
            "Exception when parsing result set: Value 18446744073709551615 is outside of valid \
             range for type Long"
        ),
        "the refusal must carry the service's own sentence for it, got {refused}"
    );

    // The same, for the JSON form of the same result set: one rule, both forms.
    let (status, json_refused) = data_api(
        &router,
        "/Execute",
        json!({
            "resourceArn": cluster.arn,
            "secretArn": cluster.secret_arn,
            "database": row.database,
            "sql": "SELECT big_val FROM readings WHERE id = 1",
            "formatRecordsAs": "JSON",
        }),
    )
    .await;
    assert_eq!(
        (status, json_refused["message"].as_str()),
        (400, refused["message"].as_str()),
        "the JSON form must be refused in the same words, got {status} {json_refused}"
    );

    // The BYTE STRING column, written by a client that escapes its bytes as a driver does and
    // read back through both doors: byte for byte on the wire, and the same bytes base64-coded
    // in the API's `blobValue`.
    let bytes: &[u8] = &[0x00, 0x01, 0xff, 0xde, 0xad, 0xbe, 0xef];
    let mut insert =
        b"INSERT INTO readings (id, blob_col) VALUES (3, '\\0\x01".to_vec();
    insert.extend_from_slice(&[0xff, 0xde, 0xad, 0xbe, 0xef]);
    insert.extend_from_slice(b"')");
    let mut session = mysql_login(
        &cluster.address,
        cluster.port,
        Transport::Plaintext,
        row.master_username,
        &cluster.password,
        Some(row.database),
    )
    .await
    .expect("the master user must be admitted");
    session
        .query_bytes(&insert)
        .await
        .expect("the byte string must be written");
    let read_natively = session
        .query_bytes(b"SELECT blob_col FROM readings WHERE id = 3")
        .await
        .expect("the byte string must be read");
    assert_eq!(
        read_natively
            .rows
            .first()
            .and_then(|row| row.first())
            .cloned()
            .flatten()
            .as_deref(),
        Some(bytes),
        "a native session must read the bytes that were written, got {:?}",
        read_natively.rows
    );
    let answered = execute(
        &router,
        row.case,
        &cluster,
        row.database,
        "SELECT blob_col FROM readings WHERE id = 3",
        None,
    )
    .await;
    assert_eq!(
        answered["records"],
        json!([[{ "blobValue": ::aws_smithy_types::base64::encode(bytes) }]]),
        "the Data API must carry the same bytes in its blobValue, got {answered}"
    );
    // The value is the bytes themselves, whichever door read them: nothing was decoded as
    // text on either side.
    let carried = answered["records"][0][0]["blobValue"]
        .as_str()
        .map(|encoded| {
            ::aws_smithy_types::base64::decode(encoded).unwrap_or_default()
        })
        .unwrap_or_default();
    assert_eq!(
        carried, bytes,
        "the bytes the Data API carried must be the bytes written, got {carried:?}"
    );
}
