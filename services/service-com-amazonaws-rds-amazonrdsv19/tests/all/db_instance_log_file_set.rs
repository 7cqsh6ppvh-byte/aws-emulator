// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the LOG FILE SET a DB instance reports: what
//! `DescribeDBLogFiles` lists for an available instance, and the properties a client
//! enumerating or tailing those files relies on.
//!
//! Every call goes over the wire through `db_instances::emulator`, the one mounting helper
//! this test target has, as a real awsQuery form POST carrying the SigV4 credential scope the
//! router keys on, and every assertion reads the XML the emulator answered with.
//!
//! The rule under test: an available DB instance's log file set is the set of files its
//! engine's own RDS log configuration writes — the engine's log, and, for a family whose log
//! Amazon RDS ROTATES into a generation file of its own, the file the server is currently
//! writing beside it — so an instance of such a family has MORE THAN ONE describable file
//! from the moment its engine has logged a line. That set is stable: two reads of the same
//! instance report the same files, no file's `LastWritten` ever moves backwards, and a page
//! of the report — `MaxRecords` publishes no window on this operation, so a client may ask
//! for a page of any size — reproduces, over its marker, exactly the set one unpaginated call
//! reports.
//!
//! The rows span what the rule generalises over: the engine families whose log rotates (MySQL
//! and MariaDB) and the families whose published naming is one file (PostgreSQL, Microsoft SQL
//! Server, Oracle and Db2), each read at its own `DBInstanceClass`. The published file names
//! come from `crate::state::engine_log`, which cites the per-engine pages of "Monitoring Amazon
//! RDS log files" they are taken from.
//!
//! Nothing here waits on the clock: the instance reaching `available` is waited for by polling
//! a REPORTING call through the one poll loop this test target has
//! (`crate::lifecycle_poll_loops::poll_until`), so what ends a wait is the CONDITION.

use service_com_amazonaws_rds_amazonrdsv19::state::engine_log;
use smithy_server_runtime::MultiServiceRouter;

use crate::db_instances::{
    call, emulator, expect_error, expect_ok, optional_text, subtrees, text, texts,
};
use crate::lifecycle_poll_loops::{poll_until, read_instance};

/// One row: an instance to create, and the log files its engine publishes.
struct Row {
    case: &'static str,
    identifier: &'static str,
    engine: &'static str,
    class: &'static str,
    /// Whether this engine's log is one Amazon RDS rotates into a generation file of its own,
    /// so the instance has that file beside the engine's log.
    rotates: bool,
}

/// The rows differ along the engine family, which is what decides the published file set.
const ROWS: &[Row] = &[
    Row {
        case: "mysql",
        identifier: "emu-logset-mysql",
        engine: "mysql",
        class: "db.t3.micro",
        rotates: true,
    },
    Row {
        case: "mariadb",
        identifier: "emu-logset-mariadb",
        engine: "mariadb",
        class: "db.m5.large",
        rotates: true,
    },
    Row {
        case: "postgres",
        identifier: "emu-logset-postgres",
        engine: "postgres",
        class: "db.t3.micro",
        rotates: false,
    },
    Row {
        case: "sqlserver-ex",
        identifier: "emu-logset-sqlserver",
        engine: "sqlserver-ex",
        class: "db.m5.large",
        rotates: false,
    },
    Row {
        case: "oracle-ee",
        identifier: "emu-logset-oracle",
        engine: "oracle-ee",
        class: "db.m5.large",
        rotates: false,
    },
    Row {
        case: "db2-se",
        identifier: "emu-logset-db2",
        engine: "db2-se",
        class: "db.m5.large",
        rotates: false,
    },
];

impl Row {
    /// The files this row's engine publishes, in the order the report pages them in.
    fn expected_files(&self) -> Vec<String> {
        let mut files = vec![engine_log::log_file_name(self.engine).to_string()];
        if self.rotates {
            files.push(engine_log::MYSQL_RUNNING_LOG_FILE.to_string());
        }
        files.sort();
        files
    }
}

/// `DescribeDBLogFiles` for one instance, with the extra members the shape names.
async fn describe_log_files(
    router: &MultiServiceRouter,
    identifier: &str,
    extra: &[(&str, &str)],
) -> (u16, String) {
    let mut members = vec![("DBInstanceIdentifier", identifier)];
    members.extend_from_slice(extra);
    call(router, "DescribeDBLogFiles", &members).await
}

/// The `(file name, last written)` pairs one report carries, in the order it reports them.
fn reported_files(body: &str) -> Vec<(String, i64)> {
    subtrees(body, "DescribeDBLogFilesDetails")
        .iter()
        .map(|entry| {
            (
                text(entry, "LogFileName"),
                text(entry, "LastWritten")
                    .parse()
                    .expect("the reported timestamp is a number"),
            )
        })
        .collect()
}

/// Create the row's instance and poll it to `available`.
async fn available_instance(router: &MultiServiceRouter, row: &Row) {
    expect_ok(
        row.case,
        call(
            router,
            "CreateDBInstance",
            &[
                ("DBInstanceIdentifier", row.identifier),
                ("Engine", row.engine),
                ("DBInstanceClass", row.class),
            ],
        )
        .await,
    );
    poll_until(
        row.case,
        &format!("{} reaching available", row.identifier),
        || read_instance(router, row.identifier),
        |status, body| {
            status == 200 && optional_text(body, "DBInstanceStatus").as_deref() == Some("available")
        },
    )
    .await;
}

#[tokio::test]
async fn an_available_instance_reports_the_log_file_set_its_engine_writes() {
    let router = emulator();

    for row in ROWS {
        available_instance(&router, row).await;
        let reported = expect_ok(row.case, describe_log_files(&router, row.identifier, &[]).await);
        let files = reported_files(&reported);
        let names: Vec<String> = files.iter().map(|(name, _)| name.clone()).collect();
        assert_eq!(
            names,
            row.expected_files(),
            "case {:?}: expected this engine's published file set, got {names:?} in {reported}",
            row.case
        );
        for (name, last_written) in &files {
            assert!(
                *last_written > 0,
                "case {:?}: {name} reports when its last line was written, got {last_written}",
                row.case
            );
        }
        // Every file the report lists is one the download serves, which is what makes the set
        // a set of files that exist rather than a list of names.
        for (name, _) in &files {
            let served = expect_ok(
                row.case,
                call(
                    &router,
                    "DownloadDBLogFilePortion",
                    &[
                        ("DBInstanceIdentifier", row.identifier),
                        ("LogFileName", name.as_str()),
                    ],
                )
                .await,
            );
            assert!(
                text(&served, "LogFileData").contains(row.identifier),
                "case {:?}: {name} holds this instance's own lines: {served}",
                row.case
            );
        }
    }
}

#[tokio::test]
async fn the_reported_set_is_the_same_on_a_second_read_and_its_timestamps_never_move_back() {
    let router = emulator();

    for row in ROWS {
        available_instance(&router, row).await;
        let first = reported_files(&expect_ok(
            row.case,
            describe_log_files(&router, row.identifier, &[]).await,
        ));
        let second = reported_files(&expect_ok(
            row.case,
            describe_log_files(&router, row.identifier, &[]).await,
        ));
        let first_names: Vec<&String> = first.iter().map(|(name, _)| name).collect();
        let second_names: Vec<&String> = second.iter().map(|(name, _)| name).collect();
        assert_eq!(
            first_names, second_names,
            "case {:?}: two reads of one instance report the same files, got {first:?} then \
             {second:?}",
            row.case
        );
        for ((name, before), (_, after)) in first.iter().zip(second.iter()) {
            assert!(
                after >= before,
                "case {:?}: {name}'s LastWritten never moves backwards, got {before} then \
                 {after}",
                row.case
            );
        }
    }
}

#[tokio::test]
async fn a_paged_report_reproduces_the_set_one_unpaginated_call_reports() {
    let router = emulator();

    for row in ROWS {
        available_instance(&router, row).await;
        let whole = reported_files(&expect_ok(
            row.case,
            describe_log_files(&router, row.identifier, &[]).await,
        ));
        assert!(
            optional_text(
                &expect_ok(
                    row.case,
                    describe_log_files(&router, row.identifier, &[]).await,
                ),
                "Marker",
            )
            .is_none(),
            "case {:?}: a report that fits in one page hands out no marker",
            row.case
        );

        // `MaxRecords` publishes no window on this operation, so a page of ONE record is a
        // page it serves: the pages walked over its marker are exactly the set above, in the
        // same order.
        let mut paged: Vec<(String, i64)> = Vec::new();
        let mut marker: Option<String> = None;
        loop {
            let mut extra = vec![("MaxRecords", "1")];
            let held = marker.clone();
            if let Some(token) = held.as_deref() {
                extra.push(("Marker", token));
            }
            let page = expect_ok(
                row.case,
                describe_log_files(&router, row.identifier, &extra).await,
            );
            let entries = reported_files(&page);
            assert!(
                entries.len() <= 1,
                "case {:?}: a page of one carries at most one record, got {page}",
                row.case
            );
            paged.extend(entries);
            marker = optional_text(&page, "Marker");
            if marker.is_none() {
                break;
            }
            assert!(
                paged.len() <= whole.len(),
                "case {:?}: the pages cannot carry more files than the whole report: \
                 {paged:?} against {whole:?}",
                row.case
            );
        }
        let paged_names: Vec<&String> = paged.iter().map(|(name, _)| name).collect();
        let whole_names: Vec<&String> = whole.iter().map(|(name, _)| name).collect();
        assert_eq!(
            paged_names, whole_names,
            "case {:?}: the paged report reproduces the unpaginated set, got {paged:?} against \
             {whole:?}",
            row.case
        );
    }
}

#[tokio::test]
async fn a_page_size_that_names_no_page_at_all_is_refused() {
    let router = emulator();
    let row = &ROWS[0];
    available_instance(&router, row).await;

    // The member publishes no window for this operation, so neither a page of one nor a page
    // far larger than every other describe of this front door pages at is a bad request; what
    // it does refuse is a value that names no page at all.
    for (case, max_records, served) in [
        ("a page of one", "1", true),
        ("the page size every other describe pages at", "100", true),
        ("a page far larger than that", "1000", true),
        ("a page of none", "0", false),
        ("a negative page", "-1", false),
    ] {
        let answer = describe_log_files(&router, row.identifier, &[("MaxRecords", max_records)])
            .await;
        if served {
            let body = expect_ok(case, answer);
            assert!(
                !texts(&body, "LogFileName").is_empty(),
                "case {case:?}: the page carries the instance's files: {body}"
            );
        } else {
            expect_error(case, answer, 400, "InvalidParameterValue");
        }
    }
}
