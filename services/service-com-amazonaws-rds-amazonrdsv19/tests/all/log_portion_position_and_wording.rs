// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for what `DownloadDBLogFilePortion` answers ABOUT A FILE: the `Marker` it
//! issues and the refusal it words for a log file the instance does not have.
//!
//! Two rules are under test.
//!
//! * The `Marker` is a POSITION inside the log file, written as two decimal integers joined
//!   by a colon — the number of lines already served and the byte offset those lines end at —
//!   and never an ordinal of the pages a caller happened to ask for. Fed back as the request
//!   `Marker` it continues exactly after the last line served, and a `Marker` that names no
//!   position of the file is answered with no data, no `Marker` to resume from and no
//!   refusal. The operation is modelled
//!   paginated on that one member (`smithy_query(query="operation",
//!   operation="DownloadDBLogFilePortion")`: `inputToken`/`outputToken` `Marker`, `pageSize`
//!   `NumberOfLines`), so the token a page hands back is the only thing a client has to resume
//!   from — and a client that stores it between runs resumes a tail from a position rather
//!   than from a count of calls.
//! * `DBLogFileNotFoundFault` (`errorKind` client, `httpError` 404, `awsQueryError` code
//!   `DBLogFileNotFoundFault`) is worded "DBLog File: `<LogFileName>` is not found on the DB
//!   instance", whose one variable part is the log file name copied from the request. The
//!   instance is NOT named: the fault is reached only once the instance has resolved.
//!
//! The rows below span what each rule generalises over — for the `Marker`, the page sizes a
//! caller may ask for (one line at a time, several, more than the file holds, and no bound at
//! all) and the ways a token can fail to name a position of the file (halves that disagree, a
//! line past its end, digits larger than any position, and values of no such form); for the
//! refusal, HOW the name comes to be one the instance does not have (a file no engine writes,
//! another engine family's log, a rotated generation nothing wrote, the general query log of a
//! silent server, a listed name in the wrong case, and a name of an entirely different
//! shape).
//!
//! Every call goes over the wire through the one mounting helper this test target has, and
//! every assertion reads the XML the emulator answered with. Nothing here waits on the clock:
//! a transition this service owes is waited out by polling a REPORTING call through
//! `crate::lifecycle_poll_loops::poll_until`, so what ends a wait is the CONDITION.

use service_com_amazonaws_rds_amazonrdsv19::state::engine_log;
use smithy_server_runtime::MultiServiceRouter;

use crate::db_instances::{
    call, emulator, expect_error, expect_ok, optional_text, text, texts, the_instance,
};
use crate::lifecycle_poll_loops::{poll_until, read_instance};

/// The engine every instance below runs, and so the log file it writes
/// (`crate::state::engine_log::log_file_name`).
const ENGINE: &str = "mysql";

/// The class every instance below is created with: the subject here is the log file, which no
/// compute class changes.
const CLASS: &str = "db.t3.micro";

/// Create an instance and poll a REPORTING call until it has reached `available`, which is
/// the state log access reaches an instance in.
async fn available_instance(router: &MultiServiceRouter, case: &str, identifier: &str) {
    expect_ok(
        case,
        call(
            router,
            "CreateDBInstance",
            &[
                ("DBInstanceIdentifier", identifier),
                ("Engine", ENGINE),
                ("DBInstanceClass", CLASS),
            ],
        )
        .await,
    );
    reach_available(router, case, identifier).await;
}

/// Poll `DescribeDBInstances` until `identifier` reports `available`.
async fn reach_available(router: &MultiServiceRouter, case: &str, identifier: &str) {
    poll_until(
        case,
        &format!("{identifier} reaching available"),
        || read_instance(router, identifier),
        |status, body| {
            status == 200 && text(&the_instance(case, body), "DBInstanceStatus") == "available"
        },
    )
    .await;
}

/// One `DownloadDBLogFilePortion` call, as the XML body of a 200.
async fn download(
    router: &MultiServiceRouter,
    case: &str,
    identifier: &str,
    log_file: &str,
    extra: &[(&str, String)],
) -> String {
    let mut params: Vec<(&str, String)> = vec![
        ("DBInstanceIdentifier", identifier.to_string()),
        ("LogFileName", log_file.to_string()),
    ];
    params.extend(extra.iter().cloned());
    expect_ok(case, call(router, "DownloadDBLogFilePortion", &params).await)
}

/// Whether `marker` is of the form Amazon RDS issues a log position in: two non-empty runs of
/// decimal digits joined by a single colon.
///
/// Written out here rather than read from the crate, so the test pins the FORM a client sees
/// on the wire instead of agreeing with whatever the implementation renders.
fn is_a_position(marker: &str) -> bool {
    let Some((lines, bytes)) = marker.split_once(':') else {
        return false;
    };
    [lines, bytes]
        .iter()
        .all(|half| !half.is_empty() && half.bytes().all(|byte| byte.is_ascii_digit()))
}

/// The two halves of a well-formed position: the lines and the bytes it names.
fn position_of(case: &str, marker: &str) -> (u64, u64) {
    assert!(
        is_a_position(marker),
        "case {case:?}: expected a Marker of the form <digits>:<digits>, got {marker:?}"
    );
    let (lines, bytes) = marker.split_once(':').expect("checked just above");
    (
        lines.parse().expect("a decimal run of digits"),
        bytes.parse().expect("a decimal run of digits"),
    )
}

/// One page-size row of the paging table.
struct PagingRow {
    case: &'static str,
    /// The `NumberOfLines` each page of this row asks for, or `None` for a row that bounds no
    /// page and so reads the rest of the file in one.
    number_of_lines: Option<i32>,
}

/// RULE: the `Marker` is a position in the file — its two halves are the lines and the bytes
/// served so far — and following it pages the file with no line lost and none repeated.
#[tokio::test]
async fn the_marker_is_a_position_the_next_page_resumes_from() {
    let router = emulator();
    let identifier = "emu-logpos-paging";
    available_instance(&router, "the paging instance", identifier).await;
    // A reboot writes another lifecycle line once the outage it owes is over, so the file
    // holds more lines than the create left it with and a one-line page really pages.
    expect_ok(
        "reboot the instance",
        call(
            &router,
            "RebootDBInstance",
            &[("DBInstanceIdentifier", identifier)],
        )
        .await,
    );
    reach_available(&router, "the rebooted instance", identifier).await;

    let log_file = engine_log::log_file_name(ENGINE);
    let rows: &[PagingRow] = &[
        PagingRow {
            case: "one line at a time",
            number_of_lines: Some(1),
        },
        PagingRow {
            case: "two lines at a time",
            number_of_lines: Some(2),
        },
        PagingRow {
            case: "more lines than the file holds",
            number_of_lines: Some(1_000),
        },
        PagingRow {
            case: "no bound at all, so one page",
            number_of_lines: None,
        },
    ];
    for row in rows {
        // The whole file as it stands for this row, which the row's pages have to add up to.
        let whole = download(&router, row.case, identifier, log_file, &[]).await;
        let all_data = text(&whole, "LogFileData");
        let line_count = all_data.lines().count();
        assert!(
            line_count >= 3,
            "case {:?}: the instance's own log must hold several lines for paging to be \
             observable, got {all_data:?}",
            row.case
        );
        assert_eq!(
            text(&whole, "AdditionalDataPending"),
            "false",
            "case {:?}: an unbounded read serves the whole file: {whole}",
            row.case
        );
        let end_of_file = text(&whole, "Marker");
        assert_eq!(
            position_of(row.case, &end_of_file),
            (line_count as u64, all_data.len() as u64),
            "case {:?}: the position at the end of the file is its line count and its byte \
             size, got {end_of_file:?} for {all_data:?}",
            row.case
        );

        let mut marker = String::new();
        let mut served = String::new();
        let mut pages = 0usize;
        loop {
            let mut extra: Vec<(&str, String)> = Vec::new();
            if let Some(lines) = row.number_of_lines {
                extra.push(("NumberOfLines", lines.to_string()));
            }
            if pages > 0 {
                extra.push(("Marker", marker.clone()));
            }
            let page = download(&router, row.case, identifier, log_file, &extra).await;
            pages += 1;
            let data = text(&page, "LogFileData");
            served.push_str(&data);
            marker = text(&page, "Marker");
            // Every page's token is a position, and that position is exactly what the caller
            // has read: the lines and the bytes served so far.
            assert_eq!(
                position_of(row.case, &marker),
                (served.lines().count() as u64, served.len() as u64),
                "case {:?}: page {pages}'s Marker must be the position served so far, got \
                 {marker:?} after {served:?}",
                row.case
            );
            let pending = text(&page, "AdditionalDataPending");
            if pending == "false" {
                break;
            }
            assert_eq!(
                pending, "true",
                "case {:?}: page {pages} must report whether more data is pending: {page}",
                row.case
            );
            assert!(
                !data.is_empty(),
                "case {:?}: page {pages} reports more data pending, so it must have served \
                 some: {page}",
                row.case
            );
            assert!(
                pages <= line_count,
                "case {:?}: paging a {line_count}-line file must terminate, got {pages} pages",
                row.case
            );
        }
        assert_eq!(
            served, all_data,
            "case {:?}: the pages must add up to the whole file, no line lost and none \
             repeated, got {served:?}",
            row.case
        );
        assert_eq!(
            marker, end_of_file,
            "case {:?}: the last page's Marker is the position at the end of the file",
            row.case
        );
        // And that last position, fed back, is where a tailing client resumes: nothing is
        // there yet, so it gets no data and the same position again.
        let tailing = download(
            &router,
            row.case,
            identifier,
            log_file,
            &[("Marker", end_of_file.clone())],
        )
        .await;
        assert_eq!(
            optional_text(&tailing, "LogFileData").unwrap_or_default(),
            "",
            "case {:?}: the position at the end of the file has nothing past it: {tailing}",
            row.case
        );
        assert_eq!(
            text(&tailing, "AdditionalDataPending"),
            "false",
            "case {:?}: nothing is pending past the end of the file: {tailing}",
            row.case
        );
    }
}

/// RULE: a `Marker` that names no position of the file is answered with no data and no
/// refusal, whatever shape it has.
#[tokio::test]
async fn a_position_the_file_does_not_hold_is_answered_with_no_data() {
    let router = emulator();
    let identifier = "emu-logpos-unissued";
    available_instance(&router, "the unissued-marker instance", identifier).await;
    let log_file = engine_log::log_file_name(ENGINE);

    // The rows span the ways a token can fail to name a position of this file: a line past
    // its end, a line of it at the wrong byte offset, the start of the file at an offset no
    // line begins at, digits naming a number past any position, and the values that are of no
    // such form at all — including the bare ordinal a page counter would have issued.
    let unissued: &[(&str, &str)] = &[
        ("a line far past the end of the file", "4096:131072"),
        ("the second line, at an offset no line begins at", "1:0"),
        ("the start of the file, at a non-zero offset", "0:7"),
        (
            "digits naming a position no file could hold",
            "99999999999999999999:99999999999999999999",
        ),
        ("a bare ordinal", "1"),
        ("a word", "not-a-marker"),
        ("a position missing its offset", "1:"),
        ("a position missing its line", ":1"),
        ("three halves", "1:2:3"),
        ("a negative line", "-1:0"),
        ("an offset that is not a decimal run", "1:0x10"),
    ];
    for (case, marker) in unissued {
        let answered = download(
            &router,
            case,
            identifier,
            log_file,
            &[("Marker", (*marker).to_string())],
        )
        .await;
        assert_eq!(
            optional_text(&answered, "LogFileData").unwrap_or_default(),
            "",
            "case {case:?}: a position this file does not hold has no data in it: {answered}"
        );
        assert_eq!(
            text(&answered, "AdditionalDataPending"),
            "false",
            "case {case:?}: nothing is pending at a position this file does not hold: \
             {answered}"
        );
        assert_eq!(
            optional_text(&answered, "Marker"),
            None,
            "case {case:?}: a token that names no position of the file issues none to resume \
             from: {answered}"
        );
    }

    // "0" is the one bare value the member documents — "the pagination token provided in the
    // previous request or '0'" — so it reads the file from its first line.
    let from_the_start = download(
        &router,
        "the documented start token",
        identifier,
        log_file,
        &[("Marker", "0".to_string())],
    )
    .await;
    let whole = download(&router, "the whole file", identifier, log_file, &[]).await;
    assert_eq!(
        text(&from_the_start, "LogFileData"),
        text(&whole, "LogFileData"),
        "Marker '0' starts at the beginning of the file: {from_the_start}"
    );
}

/// RULE: a log file name the instance does not have is the modelled 404, worded "DBLog File:
/// `<name>` is not found on the DB instance" and naming no instance.
#[tokio::test]
async fn a_log_file_the_instance_does_not_have_is_refused_as_aws_words_it() {
    let router = emulator();
    let identifier = "emu-logpos-missing";
    available_instance(&router, "the missing-file instance", identifier).await;

    let listed = expect_ok(
        "the files the instance has",
        call(
            &router,
            "DescribeDBLogFiles",
            &[("DBInstanceIdentifier", identifier)],
        )
        .await,
    );
    let files = texts(&listed, "LogFileName");
    assert!(
        files.contains(&engine_log::log_file_name(ENGINE).to_string()),
        "the instance must have the log file its engine writes, got {files:?}"
    );

    // The rows span the ways a name comes to be one this instance does not have.
    let rows: &[(&str, &str)] = &[
        (
            "a file no engine of this service writes",
            "error/not-a-log-file.log",
        ),
        ("another engine family's log", "error/postgresql.log"),
        (
            "a rotated generation nothing wrote",
            "error/mysql-error-running.log.7",
        ),
        (
            "the general query log of a server that logged no statement",
            engine_log::MYSQL_GENERAL_LOG_FILE,
        ),
        ("a listed name in the wrong case", "ERROR/MYSQL-ERROR.LOG"),
        ("a name of an entirely different shape", "x"),
    ];
    for (case, missing) in rows {
        assert!(
            !files.contains(&(*missing).to_string()),
            "case {case:?}: {missing:?} must not be a file the instance has, got {files:?}"
        );
        let refused = expect_error(
            case,
            call(
                &router,
                "DownloadDBLogFilePortion",
                &[
                    ("DBInstanceIdentifier", identifier),
                    ("LogFileName", *missing),
                ],
            )
            .await,
            404,
            "DBLogFileNotFoundFault",
        );
        let message = text(&refused, "Message");
        let expected = format!("DBLog File: {missing} is not found on the DB instance");
        assert_eq!(
            message, expected,
            "case {case:?}: expected {expected:?}, got {message:?}"
        );
        assert!(
            !message.contains(identifier),
            "case {case:?}: the refusal names the file and not the instance, got {message:?}"
        );
    }
}
