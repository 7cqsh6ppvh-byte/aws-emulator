// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the STATUS a backtrack of an Aurora MySQL DB cluster is reported
//! with, across the two operations of the backtrack API: `BacktrackDBCluster`, which
//! performs one, and `DescribeDBClusterBacktracks`, which reports the ones performed.
//!
//! The rule under test: a backtrack's `Status` is reported in the vocabulary Amazon RDS
//! reports it in — the state names the member publishes, spelled in upper case — by every
//! operation that reports it, so a client that drives the backtrack the documented way (ask
//! for one, then poll the report until the status it answers is a TERMINAL one) observes a
//! terminal status and leaves its loop. The `db-cluster-backtrack-status` filter keeps
//! selecting on the state names the `Filters` member publishes, in whatever case a caller
//! writes them, because that comparison disregards case.
//!
//! The tables span what the rule generalises over: both surfaces that report the status, a
//! report narrowed by `BacktrackIdentifier` and one that is not narrowed at all, several
//! backtracks of one cluster, and every state name the filter publishes — each in lower,
//! upper and mixed case — with the one that matches and the ones that match nothing.
//!
//! Every call goes over the wire through `db_instances::emulator`, as a real awsQuery form
//! POST, and every wait is the one poll loop this test target shares
//! (`lifecycle_poll_loops::poll_until`) on a REPORTING call.

use smithy_server_runtime::MultiServiceRouter;

use crate::db_instances::{call, emulator, expect_ok, optional_text, subtrees, text};
use crate::lifecycle_poll_loops::poll_until;

/// `[(name, value.to_string()), ..]` — the query parameters of one call.
macro_rules! params {
    ($($name:expr => $value:expr),* $(,)?) => {
        [$(($name, $value.to_string())),*]
    };
}

/// The status a DB cluster reports once the clock has settled its create.
const AVAILABLE: &str = "available";

/// A `BacktrackWindow` that turns backtracking on, well inside the published range.
const WINDOW: i64 = 3600;

/// The state names a backtrack's status may be in, from the value list the `Filters` member
/// of `DescribeDBClusterBacktracks` publishes for `db-cluster-backtrack-status` ("Accepts
/// any of the following backtrack status values: applying completed failed pending"), which
/// is the same list `BacktrackDBCluster$Status` documents.
const PUBLISHED_STATES: [&str; 4] = ["applying", "completed", "failed", "pending"];

/// The states a backtrack is SETTLED in, from what the two of them mean: "completed - The
/// backtrack has successfully been applied to or rolled back from the DB cluster" and
/// "failed - An error occurred while the backtrack was applied to or rolled back from the DB
/// cluster". A client waiting for a backtrack to settle compares the status it reads against
/// these, so one of them has to become observable.
const TERMINAL_STATES: [&str; 2] = ["COMPLETED", "FAILED"];

/// The settled state a backtrack this service applied is in: the success one of
/// [`TERMINAL_STATES`].
const COMPLETED: &str = "COMPLETED";

/// `DescribeDBClusters` naming one cluster.
async fn describe_cluster(router: &MultiServiceRouter, identifier: &str) -> (u16, String) {
    call(
        router,
        "DescribeDBClusters",
        &params!["DBClusterIdentifier" => identifier],
    )
    .await
}

/// Create an Aurora MySQL DB cluster with backtracking on and poll it to [`AVAILABLE`].
async fn a_backtrackable_cluster(router: &MultiServiceRouter, identifier: &str) {
    expect_ok(
        identifier,
        call(
            router,
            "CreateDBCluster",
            &params![
                "DBClusterIdentifier" => identifier,
                "Engine" => "aurora-mysql",
                "MasterUsername" => "clusteradmin",
                "MasterUserPassword" => "a-strong-password-1",
                "BacktrackWindow" => WINDOW,
            ],
        )
        .await,
    );
    let (body, _polls) = poll_until(
        identifier,
        &format!("{identifier} reporting {AVAILABLE}"),
        || describe_cluster(router, identifier),
        |http, body| http == 200 && optional_text(body, "Status").as_deref() == Some(AVAILABLE),
    )
    .await;
    assert_eq!(
        subtrees(&body, "DBCluster").len(),
        1,
        "case {identifier:?}: expected exactly one DBCluster, got {body}"
    );
}

/// `BacktrackDBCluster` for `identifier`, rewound to the earliest consistent time it kept,
/// and the `<BacktrackDBClusterResult>` body it answered.
///
/// `UseEarliestTimeOnPointInTimeUnavailable` is what lets one fixed instant stand for "the
/// earliest time the cluster kept", whatever the clock says when the test runs.
async fn backtrack(router: &MultiServiceRouter, case: &str, identifier: &str) -> String {
    expect_ok(
        case,
        call(
            router,
            "BacktrackDBCluster",
            &params![
                "DBClusterIdentifier" => identifier,
                "BacktrackTo" => "1970-01-01T00:00:00Z",
                "UseEarliestTimeOnPointInTimeUnavailable" => true,
            ],
        )
        .await,
    )
}

/// `DescribeDBClusterBacktracks` for `identifier`, with `extra` beyond the required cluster
/// identifier.
async fn report(
    router: &MultiServiceRouter,
    identifier: &str,
    extra: &[(&str, String)],
) -> (u16, String) {
    let mut settings: Vec<(&str, String)> = vec![("DBClusterIdentifier", identifier.to_string())];
    settings.extend(extra.iter().cloned());
    call(router, "DescribeDBClusterBacktracks", &settings).await
}

/// The `<DBClusterBacktrack>` entries of a report.
fn entries(body: &str) -> Vec<String> {
    subtrees(body, "DBClusterBacktrack")
}

/// One row of the narrowing table: how the client's poll reads the backtrack it asked for.
struct NarrowingCase {
    case: &'static str,
    /// Whether the poll names the backtrack it is waiting for, as the documented flow does
    /// ("If specified, this value is the backtrack identifier of the backtrack to be
    /// described"), or reads the cluster's whole report.
    by_identifier: bool,
}

/// Both ways a client can read the status of the backtrack it just asked for.
const NARROWINGS: [NarrowingCase; 2] = [
    NarrowingCase {
        case: "a poll narrowed to the backtrack it is waiting for",
        by_identifier: true,
    },
    NarrowingCase {
        case: "a poll reading the cluster's whole report",
        by_identifier: false,
    },
];

#[tokio::test]
async fn a_client_polling_the_report_observes_a_terminal_status_on_both_surfaces() {
    let router = emulator();
    let cluster = "emu-btv-terminal";
    a_backtrackable_cluster(&router, cluster).await;

    for (index, row) in NARROWINGS.iter().enumerate() {
        let case = row.case;
        // Each row performs one more backtrack of the same cluster, so the report the poll
        // reads holds more than the one record from the second row on.
        let answered = backtrack(&router, case, cluster).await;
        let wanted = text(&answered, "BacktrackIdentifier");
        let accepted = text(&answered, "Status");
        // The status the ACCEPT reports is one the client's vocabulary knows: a spelling it
        // does not would leave a client that compares the value unable to act on it.
        assert!(
            PUBLISHED_STATES
                .iter()
                .any(|state| state.eq_ignore_ascii_case(&accepted)),
            "case {case:?}: the accepted backtrack must report a published state, got \
             {accepted:?} in {answered}"
        );
        assert_eq!(
            accepted,
            accepted.to_ascii_uppercase(),
            "case {case:?}: a backtrack's status is reported in upper case, got {accepted:?} \
             in {answered}"
        );

        // The poll the documented flow drives: a REPORTING call, read until the status it
        // answers is terminal. Nothing but a status this service reports can end it.
        let narrowing: Vec<(&str, String)> = if row.by_identifier {
            vec![("BacktrackIdentifier", wanted.clone())]
        } else {
            Vec::new()
        };
        let (settled, _polls) = poll_until(
            case,
            "a terminal backtrack status",
            || report(&router, cluster, &narrowing),
            |http, body| {
                http == 200
                    && subtrees(body, "DBClusterBacktrack").iter().any(|entry| {
                        text(entry, "BacktrackIdentifier") == wanted
                            && TERMINAL_STATES.contains(&text(entry, "Status").as_str())
                    })
            },
        )
        .await;
        let reported = entries(&settled);
        assert_eq!(
            reported.len(),
            index + 1,
            "case {case:?}: expected the backtracks performed so far in {settled}"
        );
        let mine = reported
            .iter()
            .find(|entry| text(entry, "BacktrackIdentifier") == wanted)
            .unwrap_or_else(|| panic!("case {case:?}: the report must carry {wanted:?} in {settled}"));
        let status = text(mine, "Status");
        assert_eq!(
            status, COMPLETED,
            "case {case:?}: a backtrack this service applied reports the completed state, got \
             {status:?} in {mine}"
        );
        // One value, not one per surface: the record the report reads from is the record the
        // accept answered.
        assert_eq!(
            status, accepted,
            "case {case:?}: both surfaces must report one status, got {accepted:?} from the \
             backtrack and {status:?} from the report"
        );
    }
}

/// One row of the filter table: a value for `db-cluster-backtrack-status` and how many of
/// the cluster's backtracks it selects.
struct FilterCase {
    case: &'static str,
    value: &'static str,
    selects: usize,
}

#[tokio::test]
async fn the_status_filter_selects_on_the_published_state_names_in_any_case() {
    let router = emulator();
    let cluster = "emu-btv-filtered";
    a_backtrackable_cluster(&router, cluster).await;
    let performed = 2usize;
    for index in 0..performed {
        backtrack(&router, &format!("backtrack {index}"), cluster).await;
    }

    // Every state name the filter publishes, in the lower case the member writes them in, in
    // upper case and in mixed case: the state the cluster's backtracks are in selects them
    // all whatever the spelling, and a state none of them is in selects nothing. The states
    // the issue did not cite — `applying`, `failed`, `pending` — are in the table too.
    let mut rows: Vec<FilterCase> = Vec::new();
    for state in PUBLISHED_STATES {
        let selects = if state.eq_ignore_ascii_case(COMPLETED) {
            performed
        } else {
            0
        };
        rows.push(FilterCase {
            case: "the state name as the member writes it",
            value: state,
            selects,
        });
    }
    // The same names in the other two spellings, which the comparison must also take.
    const UPPER: [&str; 4] = ["APPLYING", "COMPLETED", "FAILED", "PENDING"];
    const MIXED: [&str; 4] = ["Applying", "Completed", "Failed", "Pending"];
    for (case, spellings) in [
        ("the state name in upper case", UPPER),
        ("the state name in mixed case", MIXED),
    ] {
        for state in spellings {
            let selects = if state.eq_ignore_ascii_case(COMPLETED) {
                performed
            } else {
                0
            };
            rows.push(FilterCase {
                case,
                value: state,
                selects,
            });
        }
    }

    for row in &rows {
        let FilterCase {
            case,
            value,
            selects,
        } = row;
        let filtered = expect_ok(
            case,
            report(
                &router,
                cluster,
                &params![
                    "Filters.Filter.1.Name" => "db-cluster-backtrack-status",
                    "Filters.Filter.1.Values.Value.1" => value,
                ],
            )
            .await,
        );
        let found = entries(&filtered);
        assert_eq!(
            found.len(),
            *selects,
            "case {case:?} {value:?}: expected {selects} record(s), got {} in {filtered}",
            found.len()
        );
        for entry in &found {
            let status = text(entry, "Status");
            assert!(
                status.eq_ignore_ascii_case(value),
                "case {case:?} {value:?}: a selected record must be in the state asked for, \
                 got {status:?} in {entry}"
            );
        }
    }
}
