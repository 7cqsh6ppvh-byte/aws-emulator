// SPDX-License-Identifier: CC0-1.0

//! The RESERVED connection slots of a PostgreSQL DB instance, as a client runs into them.
//!
//! RULE under test: a PostgreSQL server admits at most `max_connections` sessions at once,
//! and the last slots of that table are RESERVED — `superuser_reserved_connections` for the
//! roles with the SUPERUSER attribute, and `reserved_connections` for the roles with the
//! privileges of the `pg_use_reserved_connections` role — so an ordinary role (the master user
//! of a managed instance is one of those: it is no superuser, and it holds no such privilege)
//! is admitted only while a slot outside BOTH reserved pools is free, and is otherwise refused
//! with SQLSTATE 53300 and the sentence the server gives for the pool the login ran into. A
//! parameter group that sets neither reserves nothing beyond the engine's own default for the
//! superuser pool.
//!
//! Both parameters are the ENGINE's own configuration settings, which an instance carries
//! through its DB parameter group: a value a group sets for one of them is the value the
//! server runs with, whether or not the sample catalogue this front door publishes for the
//! family carries a record for that parameter — `reserved_connections` is a setting of the
//! engine, so a group of a PostgreSQL family HAS it and `ModifyDBParameterGroup` stores it.
//!
//! The rows span what the rule generalises over: the size of the table (at the smallest value
//! `max_connections` publishes and above it), which pools are reserved and how large each is
//! (none beyond the default, the superuser pool alone, both pools, and a server that reserves
//! no slot at all), and therefore both refusal sentences and the plain "too many clients" one.
//! Each row's group is created BEFORE its instance, so every value is in force on the engine
//! that comes up with it rather than waiting for a reboot.

use crate::db_instance_engine_endpoint::{
    available_instance, postgres_login, PostgresSession, Transport, DATABASE, MASTER_PASSWORD,
    MASTER_USER,
};
use crate::db_instances::{call, emulator, expect_ok};

/// The engine and release every instance below runs: the newest PostgreSQL 16 release this
/// front door publishes, whose family carries both parameters.
const ENGINE: &str = "postgres";
const ENGINE_VERSION: &str = "16.4";
const FAMILY: &str = "postgres16";

/// PostgreSQL's class for a login it has no room for: `too_many_connections`.
const TOO_MANY_CONNECTIONS: &str = "53300";

/// The three sentences a PostgreSQL server refuses a login with, as it words each: the table
/// is full, only the superuser pool is left, or only the pool the
/// `pg_use_reserved_connections` role may draw on is left.
const TABLE_IS_FULL: &str = "sorry, too many clients already";
const SUPERUSER_POOL_LEFT: &str =
    "remaining connection slots are reserved for non-replication superuser connections";
const PRIVILEGED_POOL_LEFT: &str = "remaining connection slots are reserved for roles with \
                                    privileges of the \"pg_use_reserved_connections\" role";

/// `superuser_reserved_connections`' own default, which PostgreSQL ships as 3: what a server
/// whose group sets none reserves for its superusers.
const DEFAULT_SUPERUSER_RESERVED: u32 = 3;

/// One server's configuration, and what an ordinary role's logins must meet on it.
struct Row {
    /// What this row varies, named in every assertion.
    case: &'static str,
    /// The instance and the group it carries, so no two rows share a server.
    identifier: &'static str,
    /// `max_connections`: the whole session table.
    max_connections: u32,
    /// `superuser_reserved_connections`, where the row sets it.
    superuser_reserved: Option<u32>,
    /// `reserved_connections`, where the row sets it.
    privileged_reserved: Option<u32>,
    /// How many sessions an ordinary role gets before it is refused.
    admitted: u32,
    /// The sentence the login past that is refused with.
    refusal: &'static str,
}

const ROWS: &[Row] = &[
    Row {
        case: "a server reserving nothing but the superuser default",
        identifier: "emu-slots-default",
        max_connections: 6,
        superuser_reserved: None,
        privileged_reserved: None,
        admitted: 6 - DEFAULT_SUPERUSER_RESERVED,
        refusal: SUPERUSER_POOL_LEFT,
    },
    Row {
        case: "a server reserving both pools",
        identifier: "emu-slots-both-pools",
        max_connections: 6,
        superuser_reserved: Some(1),
        privileged_reserved: Some(2),
        admitted: 3,
        refusal: PRIVILEGED_POOL_LEFT,
    },
    Row {
        case: "a larger table reserving both pools",
        identifier: "emu-slots-larger-table",
        max_connections: 7,
        superuser_reserved: Some(2),
        privileged_reserved: Some(1),
        admitted: 4,
        refusal: PRIVILEGED_POOL_LEFT,
    },
    Row {
        case: "a server that reserves no slot at all",
        identifier: "emu-slots-none-reserved",
        max_connections: 6,
        superuser_reserved: Some(0),
        privileged_reserved: Some(0),
        admitted: 6,
        refusal: TABLE_IS_FULL,
    },
];

/// `[(name, value.to_string()), ..]` — the query parameters of one call.
macro_rules! params {
    ($($name:expr => $value:expr),* $(,)?) => {
        [$(($name, $value.to_string())),*]
    };
}

/// Create the row's parameter group, carrying every parameter the row sets.
///
/// The settings are made with `pending-reboot`, which is what both published parameters admit
/// ("changes to static parameters require a reboot"), and the group is created BEFORE the
/// instance — so the engine that comes up for it starts with these values rather than owing a
/// reboot for them.
async fn group_of(router: &smithy_server_runtime::MultiServiceRouter, row: &Row) {
    expect_ok(
        row.case,
        call(
            router,
            "CreateDBParameterGroup",
            &params![
                "DBParameterGroupName" => row.identifier,
                "DBParameterGroupFamily" => FAMILY,
                "Description" => "the connection-slot suite's parameter group",
            ],
        )
        .await,
    );
    let mut settings: Vec<(String, String)> = Vec::new();
    let mut named = |name: &str, value: String| {
        let at = settings.len() / 3 + 1;
        settings.push((format!("Parameters.Parameter.{at}.ParameterName"), name.to_string()));
        settings.push((format!("Parameters.Parameter.{at}.ParameterValue"), value));
        settings.push((
            format!("Parameters.Parameter.{at}.ApplyMethod"),
            "pending-reboot".to_string(),
        ));
    };
    named("max_connections", row.max_connections.to_string());
    if let Some(reserved) = row.superuser_reserved {
        named("superuser_reserved_connections", reserved.to_string());
    }
    if let Some(reserved) = row.privileged_reserved {
        named("reserved_connections", reserved.to_string());
    }
    let request: Vec<(&str, String)> = std::iter::once((
        "DBParameterGroupName",
        row.identifier.to_string(),
    ))
    .chain(
        settings
            .iter()
            .map(|(name, value)| (name.as_str(), value.clone())),
    )
    .collect();
    expect_ok(
        row.case,
        call(router, "ModifyDBParameterGroup", &request).await,
    );
}

/// Open one session as the master user, or answer the refusal the server sent.
async fn login(address: &str, port: u16) -> Result<PostgresSession, crate::db_instance_engine_endpoint::Refusal> {
    postgres_login(
        address,
        port,
        Transport::Tls,
        MASTER_USER,
        MASTER_PASSWORD,
        Some(DATABASE),
    )
    .await
}

/// An ordinary role is admitted exactly while a slot outside both reserved pools is free, and
/// is otherwise refused with the sentence for the pool it ran into.
#[tokio::test]
async fn an_ordinary_role_is_refused_once_only_the_reserved_slots_are_left() {
    let router = emulator();
    for row in ROWS {
        group_of(&router, row).await;
        let (address, port) = available_instance(
            &router,
            row.identifier,
            ENGINE,
            &params![
                "EngineVersion" => ENGINE_VERSION,
                "DBParameterGroupName" => row.identifier,
            ],
        )
        .await;
        // The sessions are HELD: what the next login meets is the table as these left it.
        let mut held: Vec<PostgresSession> = Vec::new();
        for slot in 0..row.admitted {
            match login(&address, port).await {
                Ok(session) => held.push(session),
                Err(refusal) => panic!(
                    "case {:?}: session {} of {} must be admitted on a table of {} with {:?}/{:?} \
                     reserved, got {refusal:?}",
                    row.case,
                    slot + 1,
                    row.admitted,
                    row.max_connections,
                    row.superuser_reserved,
                    row.privileged_reserved
                ),
            }
        }
        let refusal = login(&address, port).await.err().unwrap_or_else(|| {
            panic!(
                "case {:?}: the login past the {} session(s) an ordinary role gets must be \
                 refused",
                row.case, row.admitted
            )
        });
        assert_eq!(
            (refusal.code.as_str(), refusal.message.as_str()),
            (TOO_MANY_CONNECTIONS, row.refusal),
            "case {:?}: expected the refusal the server gives for the pool this login ran \
             into, got {refusal:?}",
            row.case
        );
        // And a slot that is given back is a slot the next login takes: the pools bound how
        // many sessions are open at once, not how many may ever be opened. The server takes
        // the closed session out of its own table, so this waits for the CONDITION — a login
        // admitted — under a deadline far longer than that takes.
        drop(held.pop());
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        let readmitted = loop {
            match login(&address, port).await {
                Ok(session) => break session,
                Err(refusal) => assert!(
                    std::time::Instant::now() < deadline,
                    "case {:?}: a login must be admitted into the slot a closed session gave \
                     back, last refusal {refusal:?}",
                    row.case
                ),
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        };
        drop(readmitted);
        drop(held);
    }
}
