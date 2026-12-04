// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for two more PostgreSQL expression forms a published engine endpoint
//! serves: a value cast to `timestamp with time zone`, and `EXTRACT(<field> FROM <source>)`.
//!
//! The rules under test:
//!
//! * a value cast to `timestamptz` is the INSTANT its text names — read against the offset the
//!   text carries, or against the session's own zone where it states none — rendered in the zone
//!   the session reads the clock in, so the same instant written at any offset reads back as one
//!   value;
//! * `EXTRACT(<field> FROM <source>)` answers that field of the source: the calendar fields of a
//!   timestamp and the fields of the span of an interval, as a `numeric`.
//!
//! Each table spans what its rule generalises over — the offset the text carries and the zone
//! the session reads in on one side, the field and the kind of source on the other — rather than
//! one recorded statement, and the type each column is described under is asserted beside the
//! value: a client picks its decoder by that type.

use crate::db_instance_engine_endpoint::{
    available_instance, postgres_login, PostgresSession, Rows, Transport,
};
use crate::db_instances::emulator;

/// The master user every instance here is created with, and its test password — the suite's
/// own, as every engine-endpoint suite has.
const MASTER_USER: &str = "emuadmin";
const MASTER_PASSWORD: &str = "emu-Secret-99";
/// The `DBName` every instance here is created with.
const DATABASE: &str = "appdb";

/// The `pg_type` OIDs the row description carries for the columns asserted below.
const TIMESTAMPTZ_OID: i32 = 1184;
const NUMERIC_OID: i32 = 1700;

/// `[(name, value.to_string()), ..]` — the query parameters of one call.
macro_rules! params {
    ($($name:expr => $value:expr),* $(,)?) => {
        [$(($name, $value.to_string())),*]
    };
}

/// A PostgreSQL instance with a session open on its published endpoint.
async fn postgres_session(
    identifier: &str,
) -> (smithy_server_runtime::MultiServiceRouter, PostgresSession) {
    let router = emulator();
    let (address, port) = available_instance(
        &router,
        identifier,
        "postgres",
        &params!["EngineVersion" => "16.4"],
    )
    .await;
    let session = postgres_login(
        &address,
        port,
        Transport::Tls,
        MASTER_USER,
        MASTER_PASSWORD,
        Some(DATABASE),
    )
    .await
    .expect("the master user must be admitted");
    (router, session)
}

/// The rows a statement answered with, which it has to answer at all.
async fn rows(session: &mut PostgresSession, sql: &str) -> Rows {
    session
        .query(sql)
        .await
        .unwrap_or_else(|refusal| panic!("{sql:?} must run, got {refusal:?}"))
}

#[tokio::test]
async fn a_value_cast_to_timestamptz_is_its_instant_in_the_sessions_zone() {
    let (_router, mut session) = postgres_session("emu-pg-timestamptz").await;
    rows(&mut session, "CREATE TABLE moments (id int, at timestamptz)").await;
    rows(
        &mut session,
        "INSERT INTO moments (id, at) VALUES (1, '2024-06-01 12:00:00-07')",
    )
    .await;
    // (case, the statement, the value PostgreSQL answers)
    let cases: &[(&str, &str, &str)] = &[
        (
            "an instant written at another offset",
            "SELECT '2024-06-01 12:00:00-07'::timestamptz",
            "2024-06-01 19:00:00+00",
        ),
        (
            "the same instant written at UTC",
            "SELECT '2024-06-01 19:00:00+00'::timestamptz",
            "2024-06-01 19:00:00+00",
        ),
        (
            "the same instant written with the Z designator",
            "SELECT '2024-06-01T19:00:00Z'::timestamptz",
            "2024-06-01 19:00:00+00",
        ),
        (
            "the same instant written at a half-hour offset",
            "SELECT '2024-06-02 00:30:00+05:30'::timestamptz",
            "2024-06-01 19:00:00+00",
        ),
        (
            "the cast written as the standard spells it",
            "SELECT CAST('2024-06-01 12:00:00-07' AS timestamp with time zone)",
            "2024-06-01 19:00:00+00",
        ),
        (
            // Text that states no offset is a local time of the session's own zone.
            "text with no offset, read in the session's zone",
            "SELECT '2024-06-01 19:00:00'::timestamptz",
            "2024-06-01 19:00:00+00",
        ),
        (
            "a fraction of a second, which the value keeps",
            "SELECT '2024-06-01 19:00:00.25-00'::timestamptz",
            "2024-06-01 19:00:00.25+00",
        ),
        (
            "a date alone, which is that day's midnight",
            "SELECT '2024-06-01'::timestamptz",
            "2024-06-01 00:00:00+00",
        ),
        (
            // The same normalisation for a value the statement does not carry: what the column
            // holds is the instant, and reading it back renders that instant.
            "an instant read back out of a column",
            "SELECT at::timestamptz FROM moments WHERE id = 1",
            "2024-06-01 19:00:00+00",
        ),
    ];
    for (case, sql, expected) in cases {
        let read = rows(&mut session, sql).await;
        assert_eq!(
            read.only(),
            Some(*expected),
            "case {case:?}: expected {expected:?}, got {read:?}"
        );
        assert_eq!(
            read.type_oids.first().copied(),
            Some(TIMESTAMPTZ_OID),
            "case {case:?}: expected the column to be described under the timestamptz type, \
             got {:?}",
            read.type_oids
        );
    }

    // The ZONE is the session's: one that reads the clock in another zone reads the same
    // instant at that zone's own offset.
    rows(&mut session, "SET timezone = 'America/Los_Angeles'").await;
    for (case, sql, expected) in [
        (
            "the same instant in the zone the session set",
            "SELECT '2024-06-01 19:00:00+00'::timestamptz",
            "2024-06-01 12:00:00-07",
        ),
        (
            "text with no offset, now local to that zone",
            "SELECT '2024-06-01 12:00:00'::timestamptz",
            "2024-06-01 12:00:00-07",
        ),
        (
            // Out of daylight saving, the same zone is one hour further from UTC.
            "an instant in the winter of the same zone",
            "SELECT '2024-01-15 19:00:00+00'::timestamptz",
            "2024-01-15 11:00:00-08",
        ),
    ] {
        let read = rows(&mut session, sql).await;
        assert_eq!(
            read.only(),
            Some(expected),
            "case {case:?}: expected {expected:?}, got {read:?}"
        );
    }
}

#[tokio::test]
async fn extract_answers_the_field_of_the_source_it_names() {
    let (_router, mut session) = postgres_session("emu-pg-extract").await;
    rows(&mut session, "CREATE TABLE moments (id int, at timestamptz)").await;
    rows(
        &mut session,
        "INSERT INTO moments (id, at) VALUES (1, '2024-06-01 19:00:00+00')",
    )
    .await;
    // (case, the statement, the value PostgreSQL answers)
    //
    // The fields are the published ones: PostgreSQL's "Date/Time Functions and Operators"
    // field table — `epoch`, `year`, `month`, `day`, `hour`, `minute`, `second`, `dow`, `doy`,
    // `quarter` and `week` — over each kind of source the form takes.
    let cases: &[(&str, &str, &str)] = &[
        (
            "the epoch of an instant",
            "SELECT EXTRACT(EPOCH FROM '2024-06-01 19:00:00+00'::timestamptz)",
            "1717268400",
        ),
        (
            "the epoch of the same instant written at another offset",
            "SELECT EXTRACT(EPOCH FROM '2024-06-01 12:00:00-07'::timestamptz)",
            "1717268400",
        ),
        (
            "the year of an instant",
            "SELECT EXTRACT(YEAR FROM '2024-06-01 19:00:00+00'::timestamptz)",
            "2024",
        ),
        (
            "the month of an instant",
            "SELECT EXTRACT(MONTH FROM '2024-06-01 19:00:00+00'::timestamptz)",
            "6",
        ),
        (
            "the day of an instant",
            "SELECT EXTRACT(DAY FROM '2024-06-01 19:00:00+00'::timestamptz)",
            "1",
        ),
        (
            "the hour of an instant",
            "SELECT EXTRACT(HOUR FROM '2024-06-01 19:00:00+00'::timestamptz)",
            "19",
        ),
        (
            "the second of an instant, fraction included",
            "SELECT EXTRACT(SECOND FROM '2024-06-01 19:00:02.5+00'::timestamptz)",
            "2.5",
        ),
        (
            // 2024-06-01 was a Saturday, which `dow` numbers from Sunday.
            "the day of the week of an instant",
            "SELECT EXTRACT(DOW FROM '2024-06-01 19:00:00+00'::timestamptz)",
            "6",
        ),
        (
            "the day of the year of an instant in a leap year",
            "SELECT EXTRACT(DOY FROM '2024-06-01 19:00:00+00'::timestamptz)",
            "153",
        ),
        (
            "the quarter of an instant",
            "SELECT EXTRACT(QUARTER FROM '2024-06-01 19:00:00+00'::timestamptz)",
            "2",
        ),
        (
            "the ISO week of an instant",
            "SELECT EXTRACT(WEEK FROM '2024-06-01 19:00:00+00'::timestamptz)",
            "22",
        ),
        (
            "a field of an instant a column holds",
            "SELECT EXTRACT(YEAR FROM at) FROM moments WHERE id = 1",
            "2024",
        ),
        (
            // The form a client reads an ELAPSED time with: the span between two instants,
            // whose epoch is that span in seconds.
            "the epoch of the span between two instants",
            "SELECT EXTRACT(EPOCH FROM ('2024-01-02 06:00:00+00'::timestamptz \
             - '2024-01-01 00:00:00+00'::timestamptz))",
            "108000",
        ),
        (
            "the epoch of an interval of months, counted at thirty days a month",
            "SELECT EXTRACT(EPOCH FROM interval '1 month')",
            "2592000",
        ),
        (
            "the epoch of an interval of time",
            "SELECT EXTRACT(EPOCH FROM interval '5 minutes')",
            "300",
        ),
        (
            "the days of an interval",
            "SELECT EXTRACT(DAY FROM interval '3 days 04:00:00')",
            "3",
        ),
        (
            "the hours of the same interval",
            "SELECT EXTRACT(HOUR FROM interval '3 days 04:00:00')",
            "4",
        ),
        (
            "the years of an interval of months",
            "SELECT EXTRACT(YEAR FROM interval '14 months')",
            "1",
        ),
        (
            "the months left over in the same interval",
            "SELECT EXTRACT(MONTH FROM interval '14 months')",
            "2",
        ),
        (
            "a negative span's epoch",
            "SELECT EXTRACT(EPOCH FROM ('2024-01-01 00:00:00+00'::timestamptz \
             - '2024-01-01 00:00:30+00'::timestamptz))",
            "-30",
        ),
    ];
    for (case, sql, expected) in cases {
        let read = rows(&mut session, sql).await;
        assert_eq!(
            read.only(),
            Some(*expected),
            "case {case:?}: expected {expected:?}, got {read:?}"
        );
        assert_eq!(
            read.type_oids.first().copied(),
            Some(NUMERIC_OID),
            "case {case:?}: expected the column to be described under the numeric type, got \
             {:?}",
            read.type_oids
        );
    }

    // A field neither type has is no field to read at all, and the server says so.
    let refusal = session
        .query("SELECT EXTRACT(FORTNIGHT FROM interval '1 day')")
        .await
        .expect_err("a field the type has not got must be refused");
    assert!(
        refusal.message.contains("not recognized"),
        "expected the server to say the unit is not one of the type's, got {refusal:?}"
    );
}

#[tokio::test]
async fn a_jsonb_column_holds_the_document_the_type_stores() {
    let (_router, mut session) = postgres_session("emu-pg-jsonb").await;
    rows(&mut session, "CREATE TABLE documents (id int, doc jsonb)").await;
    // A document written with a DUPLICATE key and its keys out of order, bound as a parameter
    // the way a driver binds one: what the column holds is the value the type stores.
    session
        .query_with_params(
            "INSERT INTO documents (id, doc) VALUES (1, $1)",
            &[r#"{"k":1,"k":2,"a":[true,null]}"#],
        )
        .await
        .expect("the insert must run");
    let read = rows(&mut session, "SELECT doc::text FROM documents WHERE id = 1").await;
    assert_eq!(
        read.only(),
        Some(r#"{"a": [true, null], "k": 2}"#),
        "expected the document the type stores, got {read:?}"
    );
    // The same for a document the statement carries itself, and for the reads over it.
    rows(
        &mut session,
        r#"INSERT INTO documents (id, doc) VALUES (2, '{"b":{"c":"x"},"n":2}')"#,
    )
    .await;
    // (case, the statement, the value PostgreSQL answers)
    let cases: &[(&str, &str, Option<&str>)] = &[
        (
            "a field read as text",
            "SELECT doc ->> 'n' FROM documents WHERE id = 2",
            Some("2"),
        ),
        (
            "a nested field read as text through a path",
            "SELECT doc #>> '{b,c}' FROM documents WHERE id = 2",
            Some("x"),
        ),
        (
            "a path the document has not got",
            "SELECT doc #>> '{b,missing}' FROM documents WHERE id = 2",
            None,
        ),
        (
            "an element of an array read through a path",
            "SELECT doc #>> '{a,0}' FROM documents WHERE id = 1",
            Some("true"),
        ),
        (
            "a containment question that holds",
            r#"SELECT doc @> '{"n":2}' FROM documents WHERE id = 2"#,
            Some("t"),
        ),
        (
            "one that does not",
            r#"SELECT doc @> '{"n":9}' FROM documents WHERE id = 2"#,
            Some("f"),
        ),
        (
            "the same question the other way round",
            r#"SELECT '{"n":2}'::jsonb <@ doc FROM documents WHERE id = 2"#,
            Some("t"),
        ),
    ];
    for (case, sql, expected) in cases {
        let read = rows(&mut session, sql).await;
        assert_eq!(
            read.only(),
            *expected,
            "case {case:?}: expected {expected:?}, got {read:?}"
        );
    }
}

#[tokio::test]
async fn a_session_reads_its_own_elapsed_time_out_of_the_activity_view() {
    let (_router, mut session) = postgres_session("emu-pg-state-change").await;
    // The form an application reads an elapsed time with, over the view the server keeps of
    // its own sessions: `state_change` is "time when the state was last changed", so the span
    // between now and it is how long this session has been in the state it is in.
    let read = rows(
        &mut session,
        "SELECT state, EXTRACT(EPOCH FROM (now() - state_change)) FROM pg_stat_activity \
         WHERE pid = pg_backend_pid()",
    )
    .await;
    let row = read
        .rows
        .first()
        .unwrap_or_else(|| panic!("the session must report itself, got {read:?}"));
    assert_eq!(
        row.first().cloned().flatten().as_deref(),
        Some("active"),
        "expected the session to report the state it is running this statement in, got {read:?}"
    );
    let elapsed = row
        .get(1)
        .cloned()
        .flatten()
        .unwrap_or_else(|| panic!("the view must carry the elapsed time, got {read:?}"));
    let elapsed: f64 = elapsed
        .parse()
        .unwrap_or_else(|error| panic!("the elapsed time must be a number, got {elapsed:?}: {error}"));
    assert!(
        elapsed >= 0.0,
        "expected the time since the state changed to be a span, got {elapsed}"
    );
    // And the view carries the instant itself, which is what the span was computed from.
    let changed = rows(
        &mut session,
        "SELECT state_change FROM pg_stat_activity WHERE pid = pg_backend_pid()",
    )
    .await;
    assert!(
        changed
            .only()
            .is_some_and(|at| at.starts_with("20") && at.ends_with("+00")),
        "expected the instant the state changed at, got {changed:?}"
    );
}
