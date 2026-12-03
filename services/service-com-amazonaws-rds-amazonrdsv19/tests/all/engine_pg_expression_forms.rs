// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the PostgreSQL EXPRESSION FORMS a published engine endpoint serves:
//! the comparison a client quantifies over an array, and the `interval` type with the
//! arithmetic over it.
//!
//! The rules under test:
//!
//! * a comparison quantified over an array (`<value> <operator> ANY | SOME | ALL (<array>)`)
//!   is EVALUATED over that array's elements — whichever way the array reaches the endpoint (a
//!   bound parameter, a constructed array, a subquery) — and answers PostgreSQL's own
//!   three-valued truth;
//! * an `interval` literal denotes a span, and adding one to or subtracting it from an instant
//!   is CALENDAR arithmetic: the months move first, and a day that overflows the target month
//!   is reduced to that month's last day.
//!
//! Both tables span what the rule generalises over — the shape of the array, the operator and
//! the quantifier on one side; the unit, the direction and the month overflow on the other —
//! rather than one recorded statement. Each value asserted is the one PostgreSQL itself
//! answers with for that case, and the type each column is described under is asserted beside
//! it: a client picks its decoder by that type.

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

/// The `pg_type` OIDs the row description carries for the columns asserted below: a client
/// decodes a value by the type its column is described under.
const BOOLEAN_OID: i32 = 16;
const TIMESTAMPTZ_OID: i32 = 1184;
const INTERVAL_OID: i32 = 1186;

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
        // The default parameter group of this engine admits no login in the clear, so the
        // session is opened the way a client does: the in-band upgrade first.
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

/// The one column of every row, in the order the statement answered them.
fn column(read: &Rows) -> Vec<Option<String>> {
    read.rows
        .iter()
        .map(|row| row.first().cloned().flatten())
        .collect()
}

#[tokio::test]
async fn an_interval_added_to_an_instant_is_the_calendars_own_answer() {
    let (_router, mut session) = postgres_session("emu-pg-interval").await;
    // A stored instant too, so the arithmetic is over a COLUMN's value and not only over a
    // literal the statement carries.
    for setup in [
        "CREATE TABLE moments (id int, at timestamptz)",
        "INSERT INTO moments (id, at) VALUES (1, '2024-01-31 00:00:00+00')",
    ] {
        rows(&mut session, setup).await;
    }
    // (case, the statement, the value PostgreSQL answers, the type its column carries)
    let cases: &[(&str, &str, &str, i32)] = &[
        (
            // "if the resulting day overflows the month, it is reduced to the last day":
            // January 31 plus a month is February 29 of a leap year.
            "a month onto the last day of January of a leap year",
            "SELECT '2024-01-31 00:00:00+00'::timestamptz + interval '1 month'",
            "2024-02-29 00:00:00+00",
            TIMESTAMPTZ_OID,
        ),
        (
            "a month onto the last day of January of a common year",
            "SELECT '2023-01-31 00:00:00+00'::timestamptz + interval '1 month'",
            "2023-02-28 00:00:00+00",
            TIMESTAMPTZ_OID,
        ),
        (
            "a month off the last day of March",
            "SELECT '2024-03-31 00:00:00+00'::timestamptz - interval '1 month'",
            "2024-02-29 00:00:00+00",
            TIMESTAMPTZ_OID,
        ),
        (
            "a year off a leap day",
            "SELECT '2024-02-29 12:00:00+00'::timestamptz - interval '1 year'",
            "2023-02-28 12:00:00+00",
            TIMESTAMPTZ_OID,
        ),
        (
            "days and a time of day together",
            "SELECT '2024-01-31 23:00:00+00'::timestamptz + interval '1 day 02:30:00'",
            "2024-02-02 01:30:00+00",
            TIMESTAMPTZ_OID,
        ),
        (
            "the interval written first, which adds the same span",
            "SELECT interval '1 month' + '2024-12-15 08:30:00+00'::timestamptz",
            "2025-01-15 08:30:00+00",
            TIMESTAMPTZ_OID,
        ),
        (
            "the unit named outside the literal's quotes",
            "SELECT '2024-01-01 00:00:00+00'::timestamptz + INTERVAL '90' MINUTE",
            "2024-01-01 01:30:00+00",
            TIMESTAMPTZ_OID,
        ),
        (
            "an ISO 8601 duration, which is one of the type's input styles",
            "SELECT '2024-01-01 00:00:00+00'::timestamptz + interval 'P1M'",
            "2024-02-01 00:00:00+00",
            TIMESTAMPTZ_OID,
        ),
        (
            "weeks, which are days",
            "SELECT '2024-01-01 00:00:00+00'::timestamptz + interval '2 weeks'",
            "2024-01-15 00:00:00+00",
            TIMESTAMPTZ_OID,
        ),
        (
            "milliseconds, which carry a fraction of a second",
            "SELECT '2024-01-01 00:00:00+00'::timestamptz + interval '1500 ms'",
            "2024-01-01 00:00:01.5+00",
            TIMESTAMPTZ_OID,
        ),
        (
            "a stored instant, shifted by a month",
            "SELECT at + interval '1 month' FROM moments WHERE id = 1",
            "2024-02-29 00:00:00+00",
            TIMESTAMPTZ_OID,
        ),
        (
            // An interval READ on its own is the span it denotes, in the text form
            // PostgreSQL prints the type in.
            "an interval on its own",
            "SELECT interval '90 minutes'",
            "01:30:00",
            INTERVAL_OID,
        ),
        (
            "an interval added to an interval, which is a span of its own",
            "SELECT interval '1 day' + interval '2 hours'",
            "1 day 02:00:00",
            INTERVAL_OID,
        ),
        (
            // The difference of two timestamps is days and time, because a month is not a
            // fixed number of days.
            "the span between two instants",
            "SELECT '2024-01-02 06:00:00+00'::timestamptz - '2024-01-01 00:00:00+00'::timestamptz",
            "1 day 06:00:00",
            INTERVAL_OID,
        ),
        (
            "the same pair the other way round",
            "SELECT '2024-01-01 00:00:00+00'::timestamptz - '2024-01-02 06:00:00+00'::timestamptz",
            "-1 days -06:00:00",
            INTERVAL_OID,
        ),
        (
            "the span between a stored instant and one the statement names",
            "SELECT at - '2024-01-30 00:00:00+00'::timestamptz FROM moments WHERE id = 1",
            "1 day",
            INTERVAL_OID,
        ),
        (
            "an instant shifted and then compared with the one it was shifted from",
            "SELECT ('2024-01-01 00:00:00+00'::timestamptz + interval '36 hours') \
             - '2024-01-01 00:00:00+00'::timestamptz",
            "1 day 12:00:00",
            INTERVAL_OID,
        ),
    ];
    for (case, sql, expected, type_oid) in cases {
        let read = rows(&mut session, sql).await;
        let answered = read.only();
        assert_eq!(
            answered,
            Some(*expected),
            "case {case:?}: expected {expected:?}, got {read:?}"
        );
        assert_eq!(
            read.type_oids.first().copied(),
            Some(*type_oid),
            "case {case:?}: expected the column to be described under type {type_oid}, got \
             {:?}",
            read.type_oids
        );
    }
}

#[tokio::test]
async fn a_comparison_quantified_over_an_array_is_evaluated_over_its_elements() {
    let (_router, mut session) = postgres_session("emu-pg-quantified").await;
    for setup in [
        "CREATE TABLE members (name text, rank int)",
        "INSERT INTO members (name, rank) VALUES ('alice', 1)",
        "INSERT INTO members (name, rank) VALUES ('bob', 2)",
        "INSERT INTO members (name, rank) VALUES ('carol', 3)",
        // A name carrying the separator an array's text form uses, which only a QUOTED
        // element can hold.
        "INSERT INTO members (name, rank) VALUES ('d,e', 4)",
    ] {
        rows(&mut session, setup).await;
    }

    // The statements a driver sends: the array is ONE bound parameter, in the text form
    // PostgreSQL writes an array in.
    // (case, the statement, the array bound to it, the names it answers)
    let bound: &[(&str, &str, &str, Vec<&str>)] = &[
        (
            "names in the array",
            "SELECT name FROM members WHERE name = ANY($1) ORDER BY name",
            "{alice,carol}",
            vec!["alice", "carol"],
        ),
        (
            "the SOME spelling of the same quantifier",
            "SELECT name FROM members WHERE name = SOME($1) ORDER BY name",
            "{bob}",
            vec!["bob"],
        ),
        (
            "numbers in the array, which compare as numbers",
            "SELECT name FROM members WHERE rank = ANY($1) ORDER BY name",
            "{2,3}",
            vec!["bob", "carol"],
        ),
        (
            "an empty array, which nothing is in",
            "SELECT name FROM members WHERE name = ANY($1) ORDER BY name",
            "{}",
            vec![],
        ),
        (
            "a quoted element carrying the separator",
            "SELECT name FROM members WHERE name = ANY($1) ORDER BY name",
            "{\"d,e\"}",
            vec!["d,e"],
        ),
        (
            "every element differs",
            "SELECT name FROM members WHERE name <> ALL($1) ORDER BY name",
            "{alice,bob,\"d,e\"}",
            vec!["carol"],
        ),
        (
            "an ordering comparison over one element",
            "SELECT name FROM members WHERE rank > ANY($1) ORDER BY name",
            "{1}",
            vec!["bob", "carol", "d,e"],
        ),
        (
            "an ordering comparison over every element",
            "SELECT name FROM members WHERE rank >= ALL($1) ORDER BY name",
            "{3,4}",
            vec!["d,e"],
        ),
        (
            // "if the left-hand expression yields null … the result of ANY is ordinarily
            // null", so the row is not answered.
            "an array of null elements, which settles nothing",
            "SELECT name FROM members WHERE name = ANY($1) ORDER BY name",
            "{NULL}",
            vec![],
        ),
    ];
    for (case, sql, array, expected) in bound {
        let read = session
            .query_with_params(sql, &[array])
            .await
            .unwrap_or_else(|refusal| panic!("case {case:?}: {sql:?} must run, got {refusal:?}"));
        let answered = column(&read);
        let answered: Vec<&str> = answered
            .iter()
            .map(|value| value.as_deref().unwrap_or_default())
            .collect();
        assert_eq!(
            &answered, expected,
            "case {case:?}: expected {expected:?}, got {read:?}"
        );
    }

    // The other two shapes the array takes, which a client writes in the statement itself.
    let written: &[(&str, &str, Vec<&str>)] = &[
        (
            "an array the statement constructs",
            "SELECT name FROM members WHERE rank = ANY(ARRAY[1, 3]) ORDER BY name",
            vec!["alice", "carol"],
        ),
        (
            "an array of names the statement constructs",
            "SELECT name FROM members WHERE name <> ALL(ARRAY['alice', 'bob', 'd,e']) \
             ORDER BY name",
            vec!["carol"],
        ),
        (
            // `x = ANY (<subquery>)` is the membership predicate PostgreSQL defines it as.
            "a subquery on the right",
            "SELECT name FROM members WHERE rank = ANY(SELECT rank FROM members \
             WHERE name = 'bob') ORDER BY name",
            vec!["bob"],
        ),
        (
            "a negated subquery on the right",
            "SELECT name FROM members WHERE rank <> ALL(SELECT rank FROM members \
             WHERE rank < 3) ORDER BY name",
            vec!["carol", "d,e"],
        ),
    ];
    for (case, sql, expected) in written {
        let read = rows(&mut session, sql).await;
        let answered = column(&read);
        let answered: Vec<&str> = answered
            .iter()
            .map(|value| value.as_deref().unwrap_or_default())
            .collect();
        assert_eq!(
            &answered, expected,
            "case {case:?}: expected {expected:?}, got {read:?}"
        );
    }

    // The predicate is a value of its own, and PostgreSQL's three-valued truth is what it
    // carries: a column described as a boolean, reported in that type's own text form.
    // (case, the statement, the truth it answers)
    let truth: &[(&str, &str, Option<&str>)] = &[
        ("one element matches", "SELECT 'bob' = ANY(ARRAY['alice', 'bob'])", Some("t")),
        ("no element matches", "SELECT 'zoe' = ANY(ARRAY['alice', 'bob'])", Some("f")),
        ("every element differs", "SELECT 'zoe' <> ALL(ARRAY['alice', 'bob'])", Some("t")),
        (
            "nothing matched and an element was unknown",
            "SELECT 'zoe' = ANY(ARRAY['alice', NULL])",
            None,
        ),
        (
            "one element matched, so the unknown one settles nothing",
            "SELECT 'alice' = ANY(ARRAY['alice', NULL])",
            Some("t"),
        ),
    ];
    for (case, sql, expected) in truth {
        let read = rows(&mut session, sql).await;
        assert_eq!(
            read.only(),
            *expected,
            "case {case:?}: expected {expected:?}, got {read:?}"
        );
        assert_eq!(
            read.type_oids.first().copied(),
            Some(BOOLEAN_OID),
            "case {case:?}: a quantified comparison is a predicate, so its column carries the \
             boolean type, got {:?}",
            read.type_oids
        );
    }
}
