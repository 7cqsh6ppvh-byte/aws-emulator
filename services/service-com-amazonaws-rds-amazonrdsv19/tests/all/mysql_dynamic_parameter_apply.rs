// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for a DYNAMIC engine parameter applied with `ApplyMethod=immediate`, read
//! back through the control plane and through the engine served for the DB instance.
//!
//! The rules under test:
//!
//! * `ModifyDBParameterGroup` records the change as the CALLER's, so
//!   `DescribeDBParameters(Source='user')` reports the parameter with the submitted value
//!   verbatim; and "when the application method is immediate, changes to dynamic parameters are
//!   applied immediately to the DB instances associated with the parameter group", so the
//!   change reaches the running engine with no reboot — a session opened after it reads the new
//!   value, while a session opened before it keeps the one it connected with, because the
//!   MySQL family copies the global time zone into the session as it opens.
//! * A MySQL-family session's call of one of the engine's own date-and-time functions is
//!   answered as the MySQL Reference Manual defines that function, never by the embedded
//!   engine's same-named built-in: `TIMEDIFF(expr1, expr2)` "returns expr1 − expr2 expressed as
//!   a time value", a `TIME` rendered `[-]HH:MM:SS[.fraction]` and limited to the range a
//!   `TIME` holds, and NULL where either argument is NULL or the two are not of one type.
//!
//! The zone and the function tables span what each rule generalises over; the zone a client
//! names and the offset it has are rows, not the requirement.
//!
//! Nothing here waits out a span: the instance is reached through the poll the engine-endpoint
//! suite shares, and every assertion is on a value rather than on the wall clock.

use crate::db_instance_engine_endpoint::{
    available_instance, mysql_login, parameter_group, postgres_login, MySqlSession, Transport,
};
use crate::db_instances::{call, emulator, expect_ok, subtrees, text};

/// The master user every instance here is created with, and its test password.
const MASTER_USER: &str = "emuadmin";
const MASTER_PASSWORD: &str = "emu-Secret-99";
/// The `DBName` every instance here is created with.
const DATABASE: &str = "appdb";

/// The MySQL engine version, and the parameter-group family that matches it.
const MYSQL_VERSION: &str = "8.0.39";
const MYSQL_FAMILY: &str = "mysql8.0";

/// The MySQL family's own time-zone parameter, whose published apply type is `dynamic`.
const PARAMETER: &str = "time_zone";

/// The statement a client reads the session's own UTC offset with: the session's local clock
/// against the clock in UTC, which is exactly the zone's offset.
const OFFSET_QUERY: &str = "SELECT TIMEDIFF(NOW(), UTC_TIMESTAMP())";

/// `[(name, value.to_string()), ..]` — the query parameters of one call.
macro_rules! params {
    ($($name:expr => $value:expr),* $(,)?) => {
        [$(($name, $value.to_string())),*]
    };
}

/// One row of the zone table: the value a client gives the time-zone parameter, and the UTC
/// offset a session then reads for itself.
///
/// The offsets are the IANA time-zone database's, which is what an engine reads a zone name
/// against: none of these zones observes daylight saving, so each one's offset is the same
/// whenever this suite runs.
struct ZoneCase {
    case: &'static str,
    zone: &'static str,
    offset: &'static str,
}

/// The rows differ along the FORM of the value — a zone name and the offset from UTC the
/// MySQL family's parameter equally admits ("values can be given as … a string indicating an
/// offset from UTC") — and along the shape of the offset it has: whole hours, half an hour,
/// three quarters of an hour, and both sides of UTC.
const ZONES: &[ZoneCase] = &[
    ZoneCase {
        case: "a zone a whole number of hours ahead of UTC",
        zone: "Asia/Karachi",
        offset: "05:00:00",
    },
    ZoneCase {
        case: "a zone half an hour off the hour",
        zone: "Asia/Kolkata",
        offset: "05:30:00",
    },
    ZoneCase {
        case: "a zone three quarters of an hour off the hour",
        zone: "Asia/Kathmandu",
        offset: "05:45:00",
    },
    ZoneCase {
        case: "a zone behind UTC",
        zone: "Pacific/Honolulu",
        offset: "-10:00:00",
    },
    ZoneCase {
        case: "an offset from UTC written as one, ahead of UTC",
        zone: "+09:00",
        offset: "09:00:00",
    },
    ZoneCase {
        case: "an offset from UTC written as one, behind it",
        zone: "-03:30",
        offset: "-03:30:00",
    },
];

/// RULE: a dynamic parameter changed with `ApplyMethod=immediate` becomes observable at once —
/// as a `user`-source parameter the control plane reports with the submitted value verbatim,
/// and on the served engine, where a session opened AFTER the change reads the new value while
/// one opened before it keeps what it connected with.
#[tokio::test]
async fn a_dynamic_parameter_applied_immediately_reaches_the_served_engine() {
    let router = emulator();
    let group = "emu-dynamic-apply-group";
    parameter_group(&router, group, MYSQL_FAMILY, PARAMETER, "UTC").await;
    let (address, port) = available_instance(
        &router,
        "emu-dynamic-apply",
        "mysql",
        &params![
            "EngineVersion" => MYSQL_VERSION,
            "DBParameterGroupName" => group,
        ],
    )
    .await;

    // The session open ACROSS every change below, which must keep the zone it connected with.
    let mut opened_before = session(&address, port).await;
    let read = offset(&mut opened_before).await;
    assert_eq!(
        read.as_deref(),
        Some("00:00:00"),
        "case \"the session opened before any change\": the group started at UTC, got {read:?}"
    );

    for row in ZONES {
        expect_ok(
            row.case,
            call(
                &router,
                "ModifyDBParameterGroup",
                &params![
                    "DBParameterGroupName" => group,
                    "Parameters.Parameter.1.ParameterName" => PARAMETER,
                    "Parameters.Parameter.1.ParameterValue" => row.zone,
                    "Parameters.Parameter.1.ApplyMethod" => "immediate",
                ],
            )
            .await,
        );

        // (1) The control plane reports the change as the caller's own, with the value the
        // request sent and the method it asked for.
        let reported = expect_ok(
            row.case,
            call(
                &router,
                "DescribeDBParameters",
                &params![
                    "DBParameterGroupName" => group,
                    "Source" => "user",
                ],
            )
            .await,
        );
        let record = subtrees(&reported, "Parameter")
            .into_iter()
            .find(|parameter| text(parameter, "ParameterName") == PARAMETER)
            .unwrap_or_else(|| {
                panic!(
                    "case {:?}: the user parameters must report {PARAMETER}, got {reported}",
                    row.case
                )
            });
        for (member, expected) in [
            ("ParameterValue", row.zone),
            ("Source", "user"),
            ("ApplyMethod", "immediate"),
            ("ApplyType", "dynamic"),
        ] {
            let actual = text(&record, member);
            assert_eq!(
                actual, expected,
                "case {:?}: expected {member} {expected:?}, got {actual:?}",
                row.case
            );
        }

        // (2) ... and the change reached the engine with no reboot: a session opened now reads
        // the new zone's offset.
        let mut opened_after = session(&address, port).await;
        let read = offset(&mut opened_after).await;
        assert_eq!(
            read.as_deref(),
            Some(row.offset),
            "case {:?}: a session opened after the change must read the new zone's offset, \
             got {read:?}",
            row.case
        );

        // (3) ... while the session that was already open keeps the zone it connected with.
        let read = offset(&mut opened_before).await;
        assert_eq!(
            read.as_deref(),
            Some("00:00:00"),
            "case {:?}: the session open across the change must keep its own offset, got \
             {read:?}",
            row.case
        );
    }
}

/// RULE: a MySQL session's `TIMEDIFF` is the MySQL function — the difference of its two
/// temporal arguments as a `TIME` — and not the embedded engine's same-named built-in.
///
/// The rows span what the rule generalises over: which type the arguments convert to (a date
/// and time, a date alone, a time of day), the sign of the difference, the fractional-seconds
/// precision it carries, a magnitude past the range a `TIME` holds, and the arguments that
/// answer NULL. The two rows carrying microseconds are the Reference Manual's own `TIMEDIFF()`
/// examples, with its date delimiter written as the hyphen it also admits.
#[tokio::test]
async fn a_mysql_session_reads_the_difference_of_two_temporal_values_as_a_time() {
    let router = emulator();
    let (address, port) = available_instance(
        &router,
        "emu-timediff",
        "mysql",
        &params!["EngineVersion" => MYSQL_VERSION],
    )
    .await;
    let mut session = session(&address, port).await;

    // (case, the statement, the value it answers with)
    let rows: &[(&str, &str, Option<&str>)] = &[
        (
            "two instants a whole number of hours apart",
            "SELECT TIMEDIFF('2024-05-06 14:00:00', '2024-05-06 09:00:00')",
            Some("05:00:00"),
        ),
        (
            "the same pair the other way round, which is negative",
            "SELECT TIMEDIFF('2024-05-06 09:00:00', '2024-05-06 14:00:00')",
            Some("-05:00:00"),
        ),
        (
            "the manual's example carrying microseconds",
            "SELECT TIMEDIFF('2008-12-31 23:59:59.000001', '2008-12-30 01:01:01.000002')",
            Some("46:58:57.999999"),
        ),
        (
            "the manual's example of a one-microsecond difference",
            "SELECT TIMEDIFF('2000-01-01 00:00:00', '2000-01-01 00:00:00.000001')",
            Some("-00:00:00.000001"),
        ),
        (
            "two dates, which are midnight of each day",
            "SELECT TIMEDIFF('2024-05-07', '2024-05-06')",
            Some("24:00:00"),
        ),
        (
            "two times of day",
            "SELECT TIMEDIFF('23:59:59', '01:00:00')",
            Some("22:59:59"),
        ),
        (
            "a difference past the range a TIME holds",
            "SELECT TIMEDIFF('3000-01-01 00:00:00', '2000-01-01 00:00:00')",
            Some("838:59:59"),
        ),
        (
            "a time of day against a date and time, which are not of one type",
            "SELECT TIMEDIFF('2024-05-06 14:00:00', '09:00:00')",
            None,
        ),
        (
            "a NULL argument",
            "SELECT TIMEDIFF(NULL, '09:00:00')",
            None,
        ),
        (
            "a value naming no temporal value at all",
            "SELECT TIMEDIFF('not a time', '09:00:00')",
            None,
        ),
    ];
    for (case, sql, expected) in rows {
        let answered = session
            .query(sql)
            .await
            .unwrap_or_else(|refusal| panic!("case {case:?}: {sql:?} must run, got {refusal:?}"));
        let read = answered
            .rows
            .first()
            .and_then(|row| row.first())
            .cloned()
            .flatten();
        assert_eq!(
            read.as_deref(),
            *expected,
            "case {case:?}: expected {expected:?}, got {read:?}"
        );
        // ... and the column is described as the TIME the value is, which is the type a
        // client's own decoder picks for it. Source: the type codes in the protocol's
        // `ColumnDefinition41` (`MYSQL_TYPE_TIME`).
        assert_eq!(
            answered.type_oids.as_slice(),
            [MYSQL_TYPE_TIME].as_slice(),
            "case {case:?}: expected a TIME column, got {:?}",
            answered.type_oids
        );
    }
}

/// `MYSQL_TYPE_TIME`, the type code the protocol's `ColumnDefinition41` carries for a `TIME`
/// column.
const MYSQL_TYPE_TIME: i32 = 11;

/// RULE: the function belongs to the MySQL family's DIALECT, so a PostgreSQL session — which
/// has no such function — is answered as that engine answers an undefined function, rather than
/// being served by the embedded engine's built-in of that name.
#[tokio::test]
async fn a_postgresql_session_has_no_time_difference_function() {
    let router = emulator();
    let (address, port) = available_instance(
        &router,
        "emu-timediff-pg",
        "postgres",
        &params!["EngineVersion" => "16.4"],
    )
    .await;
    let mut session = postgres_login(
        &address,
        port,
        Transport::Tls,
        MASTER_USER,
        MASTER_PASSWORD,
        Some(DATABASE),
    )
    .await
    .expect("the master user must be admitted");

    let case = "TIMEDIFF on a PostgreSQL session";
    let refusal = session
        .query("SELECT TIMEDIFF('23:59:59', '01:00:00')")
        .await
        .expect_err("a PostgreSQL session has no TIMEDIFF");
    assert_eq!(
        (refusal.code.as_str(), refusal.message.as_str()),
        ("42883", "function TIMEDIFF() does not exist"),
        "case {case:?}: expected the engine's own answer for a function it has not got, got \
         {refusal:?}"
    );
}

/// Open a session as the master user on a MySQL instance's published endpoint.
async fn session(address: &str, port: u16) -> MySqlSession {
    mysql_login(
        address,
        port,
        Transport::Plaintext,
        MASTER_USER,
        MASTER_PASSWORD,
        Some(DATABASE),
    )
    .await
    .expect("the master user must be admitted")
}

/// The UTC offset a session reads for itself ([`OFFSET_QUERY`]).
async fn offset(session: &mut MySqlSession) -> Option<String> {
    one("the session's own offset", session, OFFSET_QUERY).await
}

/// The one value a statement answered with, or `None` for a NULL.
async fn one(case: &str, session: &mut MySqlSession, sql: &str) -> Option<String> {
    match session.query(sql).await {
        Ok(rows) => rows
            .rows
            .first()
            .and_then(|row| row.first())
            .cloned()
            .flatten(),
        Err(refusal) => panic!("case {case:?}: {sql:?} must run, got {refusal:?}"),
    }
}
