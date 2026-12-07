// SPDX-License-Identifier: CC0-1.0

//! A DB INSTANCE's engine log export, turned on and off under a live client.
//!
//! RULE under test: **the engine behind a DB instance's endpoint writes a log line for every
//! statement it runs while that instance's parameter group turns statement logging on
//! (`log_statement`, whose published values are `none`, `ddl`, `mod` and `all`), and each such
//! line is an INGESTION into the CloudWatch Logs group Amazon RDS publishes for the instance
//! and the log type — `/aws/rds/instance/<DBInstanceIdentifier>/<log type>`, in a stream named
//! after the instance — exactly while that log type is among the instance's enabled exports.
//! `ModifyDBInstance`'s `CloudwatchLogsExportConfiguration` is what moves that list, so a type
//! it enables starts delivery, a type it disables stops it, and enabling it again resumes
//! delivery.**
//!
//! Only a cross-service suite can pin this: the lines are written by the ENGINE behind the
//! instance's published endpoint (Amazon RDS) and read back through CloudWatch Logs' own
//! reader, over ONE engine assembled the way `core/router/src/lib.rs` mounts them. The
//! statements are driven over the PostgreSQL protocol itself, so what makes the engine write
//! is what a stock driver sends; the wire client, the group reader and the boot stack are the
//! sibling suite `rds_engine_log_export_to_cloudwatch_logs`'s, reused rather than copied —
//! that suite pins a CLUSTER whose export was asked for at CREATE time, and what only this
//! suite reaches is an INSTANCE whose export is moved afterwards, under a session.
//!
//! The rows span what the rule generalises over: the CLASS of statement the engine logs under
//! `log_statement=all` (a read, a data-definition statement, a statement that changes data,
//! and one the engine refuses), each read back out of the one group. The export is then driven
//! through all three phases — enabled, disabled, enabled again — so what makes the delivery
//! observable is the boundary itself rather than any one line.
//!
//! The parameter value is written in UPPER CASE (`ALL`) deliberately: Amazon RDS matches a
//! parameter's allowed values without case and stores the casing the request sent, and the
//! engine behind the endpoint reads the value the same way — so the group below fills while
//! `DescribeDBParameters` echoes `ALL` back verbatim.

use std::sync::Arc;
use std::time::Instant;

use aws_emulator_router::{build_router, InMemoryEngine};
use serde_json::json;
use smithy_server_runtime::MultiServiceRouter;

use super::query_wire::{element, opt_element};
use super::rds_cluster_lifecycle_calls::{rds, served, DEADLINE, LOOK};
use super::rds_engine_log_export_to_cloudwatch_logs::{
    filtered_events, logs, Session, BOOT_STACK_SIZE, DATABASE, MASTER_PASSWORD, MASTER_USER,
    POSTGRESQL_LOG_TYPE,
};

/// The instance every phase below runs on, and the parameter group it carries.
const INSTANCE: &str = "emu-instance-log-export";
const PARAMETER_GROUP: &str = "emu-instance-log-export-pg";

/// The DB instance class the instance is provisioned with
/// (`smithy_query(query="doc", shape="CreateDBInstanceMessage", member="DBInstanceClass")`).
const CLASS: &str = "db.t3.micro";

/// The engine the instance runs: RDS for PostgreSQL, whose server log is the `postgresql`
/// export type.
const ENGINE: &str = "postgres";

/// The release the instance runs, and the parameter group family that release carries
/// (`DescribeDBEngineVersions` publishes the pair for this engine). Amazon RDS publishes
/// `rds.force_ssl`'s default as 1 for the PostgreSQL 15 and later release lines and 0 before
/// them, so an instance of this line admits the PLAINTEXT session the shared client opens —
/// the in-band TLS upgrade is the subject of the RDS crate's own endpoint suites, not of this
/// one.
const ENGINE_VERSION: &str = "14.13";
const PARAMETER_GROUP_FAMILY: &str = "postgres14";

/// `log_statement`, and the value this suite sets it to: "`all`" logs every statement, written
/// in the casing a client may send it in.
const STATEMENT_LOGGING: &str = "log_statement";
const LOG_EVERY_STATEMENT: &str = "ALL";

/// One statement the engine runs while the export is on, and the marker its log line carries.
struct Row {
    /// What this row varies, named in every assertion.
    case: &'static str,
    /// The statement the client sends.
    statement: &'static str,
    /// The text its log line must carry: the statement's own marker, which the `statement:`
    /// line the server writes under `log_statement` repeats.
    marker: &'static str,
    /// Whether the engine SERVES the statement; a refused one is logged too, as the `ERROR`
    /// line carrying the sentence the client was told.
    served: bool,
}

/// The statements, spanning the classes `log_statement=all` covers, after the one line the
/// engine writes whatever its statement logging says.
const ROWS: &[Row] = &[
    Row {
        case: "a message the engine itself raised",
        statement: "DO $$ BEGIN RAISE LOG 'emu-marker-raised'; END $$",
        marker: "emu-marker-raised",
        served: true,
    },
    Row {
        case: "a read",
        statement: "SELECT 'emu-marker-read' AS marker",
        marker: "emu-marker-read",
        served: true,
    },
    Row {
        case: "a data-definition statement",
        statement: "CREATE TABLE emu_marker_ddl (id int, marker text)",
        marker: "emu_marker_ddl",
        served: true,
    },
    Row {
        case: "a statement that changes data",
        statement: "INSERT INTO emu_marker_ddl (id, marker) VALUES (7, 'emu-marker-write')",
        marker: "emu-marker-write",
        served: true,
    },
    Row {
        case: "a statement the engine refuses",
        statement: "SELECT * FROM emu_marker_missing_relation",
        marker: "emu_marker_missing_relation",
        served: false,
    },
];

/// The marker of the statement run while the export is OFF, which nothing may deliver.
const MARKER_WHILE_DISABLED: &str = "emu-marker-while-disabled";

/// The marker of the statement run after the export is enabled AGAIN, whose arrival is what
/// makes the absence of the one above an answer rather than a wait.
const MARKER_AFTER_RE_ENABLING: &str = "emu-marker-after-re-enabling";

/// The group the instance's PostgreSQL log is exported to.
fn log_group() -> String {
    format!("/aws/rds/instance/{INSTANCE}/{POSTGRESQL_LOG_TYPE}")
}

/// How long a read waits for a line the engine wrote to reach the group. Generous — the
/// delivery is made by the statement itself, so this is far longer than anything here takes,
/// and nothing below asserts on elapsed time.
const MARKER_DEADLINE: std::time::Duration = std::time::Duration::from_secs(30);

/// Create the parameter group with statement logging on, over the family the instance's
/// release belongs to, and assert the group reports the value the request set.
async fn group_logging_every_statement(router: &MultiServiceRouter, case: &str) {
    served(
        router,
        case,
        "CreateDBParameterGroup",
        &[
            ("DBParameterGroupName", PARAMETER_GROUP),
            ("DBParameterGroupFamily", PARAMETER_GROUP_FAMILY),
            ("Description", "every statement is logged"),
        ],
    )
    .await;
    served(
        router,
        case,
        "ModifyDBParameterGroup",
        &[
            ("DBParameterGroupName", PARAMETER_GROUP),
            ("Parameters.member.1.ParameterName", STATEMENT_LOGGING),
            ("Parameters.member.1.ParameterValue", LOG_EVERY_STATEMENT),
            ("Parameters.member.1.ApplyMethod", "immediate"),
        ],
    )
    .await;
    // The group reports the value as the request SPELLED it: the allowed values are matched
    // without case, and the casing stored is the caller's.
    let described = served(
        router,
        case,
        "DescribeDBParameters",
        &[("DBParameterGroupName", PARAMETER_GROUP)],
    )
    .await;
    let logged = parameter_value(&described, STATEMENT_LOGGING);
    assert_eq!(
        logged.as_deref(),
        Some(LOG_EVERY_STATEMENT),
        "case {case:?}: the group must report the value the request set, verbatim: {described}"
    );
}

/// The `ParameterValue` the report carries for the parameter `named`, read off the `<Parameter>`
/// entry that carries BOTH halves so a report ordered differently cannot misalign them.
fn parameter_value(xml: &str, named: &str) -> Option<String> {
    super::query_wire::blocks_of(xml, "Parameter")
        .into_iter()
        .find(|entry| opt_element(entry, "ParameterName").as_deref() == Some(named))
        .and_then(|entry| opt_element(entry, "ParameterValue"))
}

/// Create the instance with that parameter group, poll it to `available`, and answer the
/// address and port it published.
async fn available_instance(router: &MultiServiceRouter, case: &str) -> (String, u16) {
    served(
        router,
        case,
        "CreateDBInstance",
        &[
            ("DBInstanceIdentifier", INSTANCE),
            ("Engine", ENGINE),
            ("EngineVersion", ENGINE_VERSION),
            ("DBInstanceClass", CLASS),
            ("AllocatedStorage", "20"),
            ("MasterUsername", MASTER_USER),
            ("MasterUserPassword", MASTER_PASSWORD),
            ("DBName", DATABASE),
            ("DBParameterGroupName", PARAMETER_GROUP),
        ],
    )
    .await;
    let reported = poll_instance(router, case, |body| {
        opt_element(body, "DBInstanceStatus").as_deref() == Some("available")
    })
    .await;
    let address = element(&reported, "Address");
    let port: u16 = element(&reported, "Port").parse().unwrap_or_else(|error| {
        panic!("case {case:?}: the instance publishes a port a client dials: {error}")
    });
    (address, port)
}

/// Poll `DescribeDBInstances` until the instance's envelope satisfies `holds`, answering it.
async fn poll_instance(
    router: &MultiServiceRouter,
    case: &str,
    holds: impl Fn(&str) -> bool,
) -> String {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let (status, body) = rds(
            router,
            "DescribeDBInstances",
            &[("DBInstanceIdentifier", INSTANCE)],
        )
        .await;
        if status == 200 && holds(&body) {
            return body;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the instance never reached the state this phase waits for, last \
             answer HTTP {status}: {body}"
        );
        tokio::time::sleep(LOOK).await;
    }
}

/// Move the instance's exported log types, and wait until it REPORTS the list this phase
/// expects AND is running again.
///
/// `ApplyImmediately` is what makes the modification apply at once, which takes the instance
/// through `modifying` before it settles back to `available` on its own. The engine behind the
/// published endpoint admits a login only while the instance is RUNNING — a PostgreSQL server
/// that is coming up refuses the startup — so each phase waits for the instance to report
/// itself available again rather than dialling into the span it is applying the change in.
async fn export_postgresql(router: &MultiServiceRouter, case: &str, enabled: bool) {
    let member = match enabled {
        true => "CloudwatchLogsExportConfiguration.EnableLogTypes.member.1",
        false => "CloudwatchLogsExportConfiguration.DisableLogTypes.member.1",
    };
    served(
        router,
        case,
        "ModifyDBInstance",
        &[
            ("DBInstanceIdentifier", INSTANCE),
            (member, POSTGRESQL_LOG_TYPE),
            ("ApplyImmediately", "true"),
        ],
    )
    .await;
    poll_instance(router, case, |body| {
        exports_of(body).contains(&POSTGRESQL_LOG_TYPE.to_string()) == enabled
            && opt_element(body, "DBInstanceStatus").as_deref() == Some("available")
    })
    .await;
}

/// The `EnabledCloudwatchLogsExports` entries one `DBInstance` envelope reports.
fn exports_of(xml: &str) -> Vec<String> {
    super::query_wire::block_of(xml, "EnabledCloudwatchLogsExports")
        .map(|block| {
            super::query_wire::members_of(block)
                .into_iter()
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// Every message the instance's group holds, with the stream each was ingested into — and
/// NOTHING while CloudWatch Logs holds no such group at all.
///
/// "The group of an export appears once log data is published to it": a group nothing has been
/// delivered into does not exist, and a reader of it is answered the modelled not-found rather
/// than an empty page, so the two are read apart here.
async fn delivered(router: &MultiServiceRouter, case: &str) -> Vec<(String, String)> {
    if !holds_group(router, case).await {
        return Vec::new();
    }
    filtered_events(router, case, &log_group(), None).await
}

/// Whether CloudWatch Logs holds the instance's export group.
async fn holds_group(router: &MultiServiceRouter, case: &str) -> bool {
    let group = log_group();
    let answer = logs(
        router,
        "DescribeLogGroups",
        json!({ "logGroupNamePrefix": group }),
        case,
    )
    .await;
    answer["logGroups"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .any(|held| held["logGroupName"].as_str() == Some(group.as_str()))
}

/// Wait until the group holds a line carrying `marker`, and answer every message it holds.
async fn poll_for(router: &MultiServiceRouter, case: &str, marker: &str) -> Vec<(String, String)> {
    let deadline = Instant::now() + MARKER_DEADLINE;
    loop {
        let events = delivered(router, case).await;
        if events.iter().any(|(_, message)| message.contains(marker)) {
            return events;
        }
        if Instant::now() >= deadline {
            // What the two services hold when the line did not arrive, each asserted on its
            // own so a failure names which half of the export is missing rather than only
            // that nothing came.
            let groups = logs(router, "DescribeLogGroups", json!({}), case).await;
            let held: Vec<String> = groups["logGroups"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .iter()
                .filter_map(|group| group["logGroupName"].as_str().map(str::to_string))
                .collect();
            let instance = served(
                router,
                case,
                "DescribeDBInstances",
                &[("DBInstanceIdentifier", INSTANCE)],
            )
            .await;
            let parameters = served(
                router,
                case,
                "DescribeDBParameters",
                &[("DBParameterGroupName", PARAMETER_GROUP)],
            )
            .await;
            assert_eq!(
                parameter_value(&parameters, STATEMENT_LOGGING).as_deref(),
                Some(LOG_EVERY_STATEMENT),
                "case {case:?}: the group must still carry the statement logging this suite set"
            );
            assert_eq!(
                exports_of(&instance),
                vec![POSTGRESQL_LOG_TYPE.to_string()],
                "case {case:?}: the instance must still report the enabled export"
            );
            assert!(
                held.contains(&log_group()),
                "case {case:?}: the engine's lines must create the group Amazon RDS publishes \
                 for this instance ({}), got the groups {held:?}",
                log_group()
            );
            // A BOUNDED summary of what the group holds: enough to say what was delivered
            // instead, without rendering a whole log.
            let summary: Vec<String> = events
                .iter()
                .take(3)
                .map(|(stream, message)| {
                    format!("{stream}: {}", message.chars().take(200).collect::<String>())
                })
                .collect();
            assert_eq!(
                summary,
                Vec::<String>::new(),
                "case {case:?}: the group holds {} line(s), none carrying {marker:?}",
                events.len()
            );
            panic!(
                "case {case:?}: the engine's log line carrying {marker:?} must reach {}, got \
                 {events:?}",
                log_group()
            );
        }
        tokio::time::sleep(LOOK).await;
    }
}

/// The export starts when the log type is enabled, stops when it is disabled, and resumes when
/// it is enabled again — with every statement the engine ran in between carried as a line of
/// the instance's own log group.
#[test]
fn an_instances_engine_log_reaches_its_group_exactly_while_the_type_is_enabled() {
    std::thread::Builder::new()
        .name("rds-instance-log-export".to_string())
        .stack_size(BOOT_STACK_SIZE)
        .spawn(|| {
            let engine: Arc<InMemoryEngine> = Arc::new(InMemoryEngine::new());
            let mut router = build_router(engine);
            router.set_request_authentication(false);
            // `enable_all`, which is what the emulator's own boot path builds: an instance
            // create opens the engine's listener through the core, and binding a socket needs
            // the runtime's I/O driver.
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("a current-thread runtime");
            runtime.block_on(async {
                const CASE: &str = "a postgres instance exporting its server log";
                group_logging_every_statement(&router, CASE).await;
                let (address, port) = available_instance(&router, CASE).await;

                // Nothing is delivered for an instance that has turned no log type on, which
                // is what makes the export observable at all: the group does not exist yet,
                // and a group CloudWatch Logs does not hold carries no event.
                let before = delivered(&router, CASE).await;
                assert!(
                    before.is_empty(),
                    "case {CASE:?}: an instance with no export configured delivers nothing, \
                     got {before:?}"
                );

                // The export is turned on, and from here on every statement the engine logs
                // is an ingestion into the instance's own group.
                export_postgresql(&router, CASE, true).await;
                let mut session = Session::open(CASE, &address, port).await;
                for row in ROWS {
                    let answer = session.query(row.case, row.statement).await;
                    assert_eq!(
                        answer.is_ok(),
                        row.served,
                        "case {:?}: the engine must {} this statement, got {answer:?}",
                        row.case,
                        match row.served {
                            true => "serve",
                            false => "refuse",
                        }
                    );
                    let events = poll_for(&router, row.case, row.marker).await;
                    // The group is the one Amazon RDS publishes for the instance, and the
                    // stream is named after the instance whose engine wrote the line.
                    for (stream, message) in
                        events.iter().filter(|(_, message)| message.contains(row.marker))
                    {
                        assert_eq!(
                            stream, INSTANCE,
                            "case {:?}: the line is streamed under the instance that wrote \
                             it, got {stream:?} for {message:?}",
                            row.case
                        );
                    }
                }

                // Disabled: the same session goes on running statements, and nothing they
                // make the engine write reaches the group any more.
                export_postgresql(&router, CASE, false).await;
                session
                    .query(
                        CASE,
                        &format!("SELECT '{MARKER_WHILE_DISABLED}' AS marker"),
                    )
                    .await
                    .unwrap_or_else(|refusal| {
                        panic!(
                            "case {CASE:?}: the engine serves a statement whatever the export \
                             carries, got {refusal:?}"
                        )
                    });

                // Enabled again: delivery resumes, and the line that arrives is the one run
                // AFTER the re-enabling. Its arrival is what makes the absence of the line
                // above an answer rather than a wait — the two were run in that order on one
                // session, so a delivered earlier line would be in the group by now.
                export_postgresql(&router, CASE, true).await;
                session
                    .query(
                        CASE,
                        &format!("SELECT '{MARKER_AFTER_RE_ENABLING}' AS marker"),
                    )
                    .await
                    .unwrap_or_else(|refusal| {
                        panic!("case {CASE:?}: the engine serves the statement, got {refusal:?}")
                    });
                let events = poll_for(&router, CASE, MARKER_AFTER_RE_ENABLING).await;
                assert!(
                    !events
                        .iter()
                        .any(|(_, message)| message.contains(MARKER_WHILE_DISABLED)),
                    "case {CASE:?}: a statement run while the export was disabled delivers \
                     nothing, got {events:?}"
                );
            });
        })
        .expect("a thread with the boot stack")
        .join()
        .expect("the suite thread");
}
