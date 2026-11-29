// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the TIME ZONE a session on an engine endpoint reads the clock in.
//!
//! The rule under test: each engine reads and prints the clock in the zone its own
//! time-zone setting names — PostgreSQL's `timezone` ("sets the time zone for displaying and
//! interpreting time stamps", default `UTC` on Amazon RDS) and the MySQL family's `time_zone`
//! — so the value the resource's DB parameter group holds for that parameter is the zone the
//! engine's date-and-time functions answer in, a session is told that zone as it opens, and a
//! session opened after the parameter changed reads the clock in the NEW zone. The functions
//! whose own names say UTC (`UTC_TIMESTAMP()`) stay in UTC whatever the session's zone is.
//!
//! The table spans what the rule generalises over: the shape of the zone's offset (whole
//! hours, half an hour, three quarters of an hour, behind UTC and UTC itself), a zone no
//! calendar has, both sides of the parameter (set by the group and left at the engine's
//! default), and both engine families.
//!
//! Every client here speaks the engine's own wire through the clients the engine-endpoint
//! suite publishes, so what these assertions read is the protocol a stock driver reads.
//!
//! Nothing here waits out a span: the state the clock owes an instance is reached by polling
//! a REPORTING call, through the helpers those suites share.

use crate::db_instance_engine_endpoint::{
    available_instance, mysql_login, parameter_group, postgres_login, MySqlSession,
    PostgresSession, Transport,
};
use crate::db_instances::{call, emulator, expect_ok};

/// The master user every instance here is created with, and its test password — the only
/// place either appears.
const MASTER_USER: &str = "emuadmin";
const MASTER_PASSWORD: &str = "emu-Secret-99";
/// The `DBName` every instance here is created with.
const DATABASE: &str = "appdb";

/// The engine version and the matching DB parameter group family every PostgreSQL instance
/// here is created with.
const POSTGRES_VERSION: &str = "16.4";
const POSTGRES_FAMILY: &str = "postgres16";

/// `[(name, value.to_string()), ..]` — the query parameters of one call.
macro_rules! params {
    ($($name:expr => $value:expr),* $(,)?) => {
        [$(($name, $value.to_string())),*]
    };
}

/// One row of the zone table: the value the group gives the engine's time-zone parameter,
/// and the UTC offset a PostgreSQL session then prints after a `timestamp with time zone`.
///
/// The offsets are the IANA time-zone database's, which is what the engines read a zone name
/// against: none of these zones observes daylight saving, so each one's offset is the same
/// whenever this suite runs — Asia/Karachi is five hours ahead of UTC, Asia/Kolkata five and
/// a half, Asia/Kathmandu five and three quarters, and Pacific/Honolulu ten behind.
/// PostgreSQL prints the hours alone where the zone is a whole number of hours from UTC and
/// the minutes as well where it is not.
struct ZoneCase {
    case: &'static str,
    /// What the group sets `timezone` to, or `None` to leave the parameter at the engine's
    /// own default.
    configured: Option<&'static str>,
    /// The zone the session reports for itself.
    reported: &'static str,
    /// The offset text a `timestamp with time zone` carries.
    offset: &'static str,
    /// That offset in seconds, which is what the local reading is checked to be shifted by.
    offset_seconds: i64,
}

const ZONES: &[ZoneCase] = &[
    ZoneCase {
        case: "a zone a whole number of hours ahead of UTC",
        configured: Some("Asia/Karachi"),
        reported: "Asia/Karachi",
        offset: "+05",
        offset_seconds: 5 * 3_600,
    },
    ZoneCase {
        case: "a zone half an hour off the hour",
        configured: Some("Asia/Kolkata"),
        reported: "Asia/Kolkata",
        offset: "+05:30",
        offset_seconds: 5 * 3_600 + 1_800,
    },
    ZoneCase {
        case: "a zone three quarters of an hour off the hour",
        configured: Some("Asia/Kathmandu"),
        reported: "Asia/Kathmandu",
        offset: "+05:45",
        offset_seconds: 5 * 3_600 + 2_700,
    },
    ZoneCase {
        case: "a zone behind UTC",
        configured: Some("Pacific/Honolulu"),
        reported: "Pacific/Honolulu",
        offset: "-10",
        offset_seconds: -10 * 3_600,
    },
    ZoneCase {
        case: "UTC, named by the group",
        configured: Some("UTC"),
        reported: "UTC",
        offset: "+00",
        offset_seconds: 0,
    },
    ZoneCase {
        case: "a group that sets no zone at all, which leaves the engine's default",
        configured: None,
        reported: "UTC",
        offset: "+00",
        offset_seconds: 0,
    },
    ZoneCase {
        case: "a value no calendar has, which leaves the reading in UTC",
        configured: Some("Mars/Olympus_Mons"),
        reported: "Mars/Olympus_Mons",
        offset: "+00",
        offset_seconds: 0,
    },
];

/// How far the local reading a session answers with may be from this process's own clock,
/// shifted by the zone's offset: a generous window, because the two readings are taken by
/// different clocks at different moments and what is under test is the SHIFT, not how fast
/// the host runs.
const CLOCK_WINDOW_SECONDS: i64 = 600;

/// Open a session as the master user on a PostgreSQL instance's published endpoint.
async fn session(address: &str, port: u16) -> PostgresSession {
    postgres_login(
        address,
        port,
        Transport::Tls,
        MASTER_USER,
        MASTER_PASSWORD,
        Some(DATABASE),
    )
    .await
    .expect("the master user must be admitted")
}

/// The one value a statement answered with.
async fn value(case: &str, session: &mut PostgresSession, sql: &str) -> String {
    match session.query(sql).await {
        Ok(rows) => rows.only().unwrap_or_default().to_string(),
        Err(refusal) => panic!("case {case:?}: {sql:?} must run, got {refusal:?}"),
    }
}

/// The seconds since the epoch the local date and time `rendered` names, read as if it were
/// UTC: the LOCAL fields of the instant, which is what a wall clock in that zone reads.
///
/// Read through the one reading of a written date and time this workspace has, so the test
/// parses no calendar of its own.
fn local_epoch_seconds(case: &str, rendered: &str) -> i64 {
    // The offset, where the value carries one, follows the TIME — so the sign is looked for
    // after the space, never among the date's own hyphens.
    let fields = match rendered.split_once(' ') {
        Some((date, time)) => {
            let time = time
                .rsplit_once(['+', '-'])
                .map_or(time, |(fields, _)| fields);
            format!("{date} {time}")
        }
        None => rendered.to_string(),
    };
    ::service_common::sql_dialect_time::epoch_seconds_of(&fields).unwrap_or_else(|| {
        panic!("case {case:?}: {rendered:?} must be a rendered date and time")
    })
}

/// This process's own clock, as whole seconds since the epoch.
fn now_epoch_seconds() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

/// RULE: a PostgreSQL session reports the zone its instance's `timezone` parameter names and
/// reads the clock in it — the local fields of the instant, with that zone's offset printed
/// after them.
#[tokio::test]
async fn a_postgresql_session_reads_the_clock_in_the_zone_its_parameter_group_names() {
    for (index, row) in ZONES.iter().enumerate() {
        // Each row gets its own emulator, so one row's records cannot carry into the next.
        let router = emulator();
        let group = format!("emu-tz-group-{index}");
        let mut create: Vec<(&str, String)> = params!["EngineVersion" => POSTGRES_VERSION].to_vec();
        // A row that sets no zone runs on the default group, which is where the engine's own
        // default stands.
        if let Some(zone) = row.configured {
            parameter_group(&router, &group, POSTGRES_FAMILY, "timezone", zone).await;
            create.push(("DBParameterGroupName", group.clone()));
        }
        let identifier = format!("emu-tz-postgres-{index}");
        let (address, port) =
            available_instance(&router, &identifier, "postgres", &create).await;
        let mut session = session(&address, port).await;

        let shown = value(row.case, &mut session, "SHOW timezone").await;
        assert_eq!(
            shown, row.reported,
            "case {:?}: the session must report the zone in force, got {shown:?}",
            row.case
        );
        // Every reading of the setting agrees: the function and the catalog report the zone
        // the session is really rendering timestamps in.
        for sql in [
            "SELECT current_setting('timezone')",
            "SELECT setting FROM pg_settings WHERE name = 'timezone'",
        ] {
            let read = value(row.case, &mut session, sql).await;
            assert_eq!(
                read, row.reported,
                "case {:?}: {sql:?} must agree with SHOW timezone, got {read:?}",
                row.case
            );
        }
        let rendered = value(row.case, &mut session, "SELECT now()").await;
        assert!(
            rendered.ends_with(row.offset),
            "case {:?}: expected a timestamp carrying the offset {:?}, got {rendered:?}",
            row.case,
            row.offset
        );
        // And the value really is the local reading: its fields are this process's own
        // clock moved by that offset, rather than UTC with another offset printed after it.
        let local = local_epoch_seconds(row.case, &rendered);
        let expected = now_epoch_seconds() + row.offset_seconds;
        assert!(
            (local - expected).abs() <= CLOCK_WINDOW_SECONDS,
            "case {:?}: expected the local fields of the instant shifted by {} seconds \
             (about {expected}), got {rendered:?} ({local})",
            row.case,
            row.offset_seconds
        );
    }
}

/// RULE: the zone is read when a session OPENS, so a session opened after the instance's
/// time-zone parameter was changed reads the clock in the new zone — which is what a client
/// that configures its instance's time zone through its parameter group then observes — while
/// a session already open keeps reading the zone it opened with.
#[tokio::test]
async fn a_session_opened_after_the_parameter_changed_reads_the_new_zone() {
    let router = emulator();
    let group = "emu-tz-applied-group";
    parameter_group(&router, group, POSTGRES_FAMILY, "timezone", "UTC").await;
    let (address, port) = available_instance(
        &router,
        "emu-tz-applied",
        "postgres",
        &params![
            "EngineVersion" => POSTGRES_VERSION,
            "DBParameterGroupName" => group,
        ],
    )
    .await;
    let case = "before the change";
    let mut before = session(&address, port).await;
    let rendered = value(case, &mut before, "SELECT now()").await;
    assert!(
        rendered.ends_with("+00"),
        "case {case:?}: the zone the group started at is UTC, got {rendered:?}"
    );

    // The change, applied to the running engine: `timezone` is a dynamic parameter, so
    // "changes to dynamic parameters are applied immediately".
    expect_ok(
        "the applied change",
        call(
            &router,
            "ModifyDBParameterGroup",
            &params![
                "DBParameterGroupName" => group,
                "Parameters.Parameter.1.ParameterName" => "timezone",
                "Parameters.Parameter.1.ParameterValue" => "Asia/Karachi",
                "Parameters.Parameter.1.ApplyMethod" => "immediate",
            ],
        )
        .await,
    );

    let case = "a session opened after the change";
    let mut after = session(&address, port).await;
    let shown = value(case, &mut after, "SHOW timezone").await;
    assert_eq!(
        shown, "Asia/Karachi",
        "case {case:?}: the new session must report the zone now in force, got {shown:?}"
    );
    let through_function = value(case, &mut after, "SELECT current_setting('timezone')").await;
    assert_eq!(
        through_function, "Asia/Karachi",
        "case {case:?}: current_setting must agree with SHOW, got {through_function:?}"
    );
    let rendered = value(case, &mut after, "SELECT now()").await;
    assert!(
        rendered.ends_with("+05"),
        "case {case:?}: expected the new zone's offset, got {rendered:?}"
    );

    // And the session that was ALREADY open keeps the zone it opened with: the zone is part
    // of how a session was started, so a change applied under it does not move it.
    let case = "the session open across the change";
    let shown = value(case, &mut before, "SHOW timezone").await;
    assert_eq!(
        shown, "UTC",
        "case {case:?}: the open session must keep reporting the zone it opened with, got \
         {shown:?}"
    );
    let through_function = value(case, &mut before, "SELECT current_setting('timezone')").await;
    assert_eq!(
        through_function, "UTC",
        "case {case:?}: current_setting must agree with SHOW, got {through_function:?}"
    );
    let rendered = value(case, &mut before, "SELECT now()").await;
    assert!(
        rendered.ends_with("+00"),
        "case {case:?}: the open session must keep reading UTC, got {rendered:?}"
    );
}

/// RULE: a MySQL session reads its local-time functions in the zone its `time_zone` variable
/// names, while the functions whose own names say UTC stay in UTC — so the two readings of
/// one session differ by exactly that zone's offset.
#[tokio::test]
async fn a_mysql_session_reads_its_local_functions_in_the_zone_and_the_utc_ones_in_utc() {
    let router = emulator();
    let group = "emu-tz-mysql-group";
    // The MySQL family spells the setting `time_zone`, and takes a fixed offset as well as a
    // zone name ("values can be given as … a string indicating an offset from UTC").
    parameter_group(&router, group, "mysql8.0", "time_zone", "Asia/Kathmandu").await;
    let (address, port) = available_instance(
        &router,
        "emu-tz-mysql",
        "mysql",
        &params![
            "EngineVersion" => "8.0.39",
            "DBParameterGroupName" => group,
        ],
    )
    .await;
    let mut session = mysql_login(
        &address,
        port,
        Transport::Plaintext,
        MASTER_USER,
        MASTER_PASSWORD,
        Some(DATABASE),
    )
    .await
    .expect("the master user must be admitted");

    let case = "a MySQL session in a +05:45 zone";
    let variable = mysql_value(case, &mut session, "SELECT @@time_zone").await;
    assert_eq!(
        variable, "Asia/Kathmandu",
        "case {case:?}: the session must report the zone in force, got {variable:?}"
    );
    let local = mysql_value(case, &mut session, "SELECT NOW()").await;
    let utc = mysql_value(case, &mut session, "SELECT UTC_TIMESTAMP()").await;
    let difference = local_epoch_seconds(case, &local) - local_epoch_seconds(case, &utc);
    // The two readings are taken a moment apart, so the difference is the zone's offset up
    // to the second boundary that may fall between them.
    assert!(
        (difference - (5 * 3_600 + 2_700)).abs() <= 2,
        "case {case:?}: expected NOW() to lead UTC_TIMESTAMP() by the zone's offset, got \
         {difference} seconds between {local:?} and {utc:?}"
    );
}

/// The one value a MySQL session's statement answered with.
async fn mysql_value(case: &str, session: &mut MySqlSession, sql: &str) -> String {
    match session.query(sql).await {
        Ok(rows) => rows.only().unwrap_or_default().to_string(),
        Err(refusal) => panic!("case {case:?}: {sql:?} must run, got {refusal:?}"),
    }
}
