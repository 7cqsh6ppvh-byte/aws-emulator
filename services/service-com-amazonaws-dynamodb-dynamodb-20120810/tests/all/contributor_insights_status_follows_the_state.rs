// SPDX-License-Identifier: CC0-1.0

//! That the `ContributorInsightsStatus` an `UpdateContributorInsights` answers is DERIVED from
//! the addressed resource's stored key access insights state after the action is applied, and
//! never a constant the action's own branch writes.
//!
//! The rule pinned here: ONE identical `DISABLE` request — same table, same (absent) mode, same
//! action — is answered differently depending only on the state the resource it addresses is
//! in, and every answer is the status a reader reports for that same resource: the transitional
//! member while the teardown that call starts is outstanding, the settled member where the
//! resource's insights are already off and nothing is left to tear down, and the modelled
//! refusal where the resource carries no configuration the action could apply to. The status
//! therefore never regresses: a call that answered the settled member is not followed by a read
//! reporting the transitional one.
//!
//! `UpdateContributorInsights` takes a required `TableName`, an optional `IndexName`, a required
//! `ContributorInsightsAction` and an optional `ContributorInsightsMode`, and answers
//! `ContributorInsightsStatus` out of the enum DISABLED | DISABLING | ENABLED | ENABLING |
//! FAILED beside the mode in force
//! (`smithy_query(query="operation",operation="UpdateContributorInsights")`); the two members a
//! disable can answer are the two of its own direction.
//!
//! The rows differ along what the rule generalises over: the STATE the resource is in when the
//! disable arrives (never configured, insights settled on, insights settled off by an earlier
//! disable, and insights turned on again after one — so the direction reverses after a round
//! trip), the resource addressed (a table's own setting and a global secondary index's, which
//! carry one configuration each), the mode the resource was configured under (both members of
//! the modelled `ContributorInsightsMode` catalog), and the mode the disabling request names
//! (none and each member of that catalog), which no row's status depends on.
//!
//! Every call goes over the wire (`POST /` with
//! `X-Amz-Target: DynamoDB_20120810.<OperationName>`) through the same `MultiServiceRouter` the
//! emulator's front doors use, and every wait is a poll for the CONDITION
//! ([`crate::emulator::insights_when`]), never a fixed sleep.

use serde_json::{json, Value};
use service_com_amazonaws_dynamodb_dynamodb_20120810::ops::types::CONTRIBUTOR_INSIGHTS_STATUS_VALUES;
use smithy_server_runtime::MultiServiceRouter;

use crate::contributor_insights::{create_table, describe_insights, set_insights};
use crate::emulator::{call, describe_when_active, emulator, error_code, insights_when, message};

/// The two members of the modelled `ContributorInsightsMode` catalog
/// (`smithy_query(query="shape",shape="ContributorInsightsMode")`): "all access and throttled
/// events" and "throttled events only".
const WIDER_MODE: &str = "ACCESSED_AND_THROTTLED_KEYS";
const NARROWER_MODE: &str = "THROTTLED_KEYS";

/// The two members `ContributorInsightsStatus` carries for the disable DIRECTION: the
/// transitional one and the settled one it leads to.
const DISABLING: &str = "DISABLING";
const DISABLED: &str = "DISABLED";

/// How DynamoDB refuses a `DISABLE` against a resource that carries no key access insights
/// configuration to turn off: the whole sentence is fixed text, naming neither the table nor the
/// index.
const NOT_DISABLEABLE: &str = "Table or Index is not in a valid state to update Key Access \
                               Insights: ContributorInsights Status must be ENABLED or FAILED \
                               to perform DISABLE operation.";

/// The global secondary index every table in this suite carries, so a row can address an index's
/// own setting beside the table's.
const INDEX: &str = "Derived.Index";

/// The state one resource's key access insights are in when the identical disable arrives.
#[derive(Clone, Copy, Debug)]
enum Prior {
    /// No update has ever named the resource.
    NeverConfigured,
    /// An enable has been accepted and the clock has made its move to the settled status due.
    SettledOn,
    /// An accepted disable has turned the insights off and that move has fallen due too, so
    /// there is nothing left to tear down.
    SettledOff,
    /// Turned off and then on again, so the direction reverses after a full round trip.
    OnAgain,
}

/// What the identical disable is answered with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Answer {
    /// HTTP 400 `ValidationException` carrying [`NOT_DISABLEABLE`].
    Refused,
    /// HTTP 200 carrying this `ContributorInsightsStatus`.
    Served(&'static str),
}

/// One row: the state the resource is driven to, the table it is driven on, the mode the enables
/// of that walk configure it under last, and the answer the identical disable earns.
struct Row {
    case: &'static str,
    table: &'static str,
    prior: Prior,
    configured: Option<&'static str>,
    answer: Answer,
}

/// The rows, one state per row, each on its own table so no row's walk can reach another's
/// resource.
const ROWS: &[Row] = &[
    Row {
        case: "no update has ever named it",
        table: "InsightsDerivedUnconfigured",
        prior: Prior::NeverConfigured,
        configured: None,
        answer: Answer::Refused,
    },
    Row {
        case: "its insights are settled on",
        table: "InsightsDerivedOn",
        prior: Prior::SettledOn,
        configured: Some(WIDER_MODE),
        answer: Answer::Served(DISABLING),
    },
    Row {
        case: "an earlier disable has already torn them down",
        table: "InsightsDerivedOff",
        prior: Prior::SettledOff,
        configured: Some(NARROWER_MODE),
        answer: Answer::Served(DISABLED),
    },
    Row {
        case: "they were turned on again after a disable",
        table: "InsightsDerivedOnAgain",
        prior: Prior::OnAgain,
        configured: Some(WIDER_MODE),
        answer: Answer::Served(DISABLING),
    },
];

/// The member a response omits reads as `Null`, whether the body left it out or carried it null.
fn reported(body: &Value, member: &str) -> Value {
    body.get(member).cloned().unwrap_or(Value::Null)
}

/// Every resource of one table a row runs against: the table's own setting and its index's,
/// which carry a configuration each.
fn resources() -> [(&'static str, Option<&'static str>); 2] {
    [
        ("the table's own setting", None),
        ("its index's setting", Some(INDEX)),
    ]
}

/// Send one `UpdateContributorInsights(DISABLE)`, with the HTTP status and body it answered.
async fn disable(
    router: &MultiServiceRouter,
    table: &str,
    index: Option<&str>,
    mode: Option<&str>,
) -> (u16, Value) {
    let mut request = json!({"TableName": table, "ContributorInsightsAction": "DISABLE"});
    if let Some(index) = index {
        request["IndexName"] = json!(index);
    }
    if let Some(mode) = mode {
        request["ContributorInsightsMode"] = json!(mode);
    }
    call(router, "UpdateContributorInsights", request).await
}

/// Drive one row's table to the state it is about: the table is made ready, and its own setting
/// and its index's are driven to that state TOGETHER, so the suite waits one set of spans rather
/// than one per resource.
async fn walk(router: &MultiServiceRouter, row: &Row) {
    describe_when_active(router, row.case, row.table).await;
    let [(first, own), (second, indexed)] = resources();
    let (own_case, indexed_case) = (
        format!("{first}, {}", row.case),
        format!("{second}, {}", row.case),
    );
    tokio::join!(
        reach(router, &own_case, row.table, own, row.prior),
        reach(router, &indexed_case, row.table, indexed, row.prior),
    );
}

/// Drive one resource to the state a row is about, waiting every accepted action out by POLLING
/// the reader for the status it settles on.
async fn reach(
    router: &MultiServiceRouter,
    case: &str,
    table: &str,
    index: Option<&str>,
    prior: Prior,
) {
    // The mode each walk's last enable names is the row's configuration; an earlier enable of
    // the same walk names the other member, so both are exercised.
    match prior {
        Prior::NeverConfigured => {}
        Prior::SettledOn => {
            set_insights(router, table, index, "ENABLE", Some(WIDER_MODE)).await;
            insights_when(router, case, table, index, "ENABLED").await;
        }
        Prior::SettledOff => {
            set_insights(router, table, index, "ENABLE", Some(NARROWER_MODE)).await;
            insights_when(router, case, table, index, "ENABLED").await;
            set_insights(router, table, index, "DISABLE", None).await;
            insights_when(router, case, table, index, DISABLED).await;
        }
        Prior::OnAgain => {
            set_insights(router, table, index, "ENABLE", Some(NARROWER_MODE)).await;
            insights_when(router, case, table, index, "ENABLED").await;
            set_insights(router, table, index, "DISABLE", None).await;
            insights_when(router, case, table, index, DISABLED).await;
            set_insights(router, table, index, "ENABLE", Some(WIDER_MODE)).await;
            insights_when(router, case, table, index, "ENABLED").await;
        }
    }
}

/// RULE: the status one identical disable answers is the one the state of the resource it
/// addresses derives, so the same request earns a different member on each row — and the
/// refusal where there is no configuration to apply it to.
#[tokio::test]
async fn one_identical_disable_answers_the_status_the_addressed_state_derives() {
    let router = emulator();
    for row in ROWS {
        create_table(&router, row.table, &[INDEX]).await;
    }
    // Every row's table is driven to its own state, all of them together: the states below are
    // what the one identical disable is then answered against, and each row has its own table,
    // so no walk can reach another row's resources.
    assert_eq!(
        ROWS.len(),
        4,
        "case the walks: every row of the table is driven to its own state"
    );
    tokio::join!(
        walk(&router, &ROWS[0]),
        walk(&router, &ROWS[1]),
        walk(&router, &ROWS[2]),
        walk(&router, &ROWS[3]),
    );

    for row in ROWS {
        for (resource, index) in resources() {
            let case = format!("{resource}, {}", row.case);
            let (code, body) = disable(&router, row.table, index, None).await;
            match row.answer {
                Answer::Refused => {
                    assert_eq!(
                        (code, error_code(&body), message(&body)),
                        (
                            400,
                            "ValidationException".to_string(),
                            NOT_DISABLEABLE.to_string()
                        ),
                        "case {case:?}: a disable of insights no enable has configured is \
                         refused over the statuses the action requires, got {code} with {body}"
                    );
                    // And the refused call wrote nothing: the resource is still the one no
                    // update has named, reported off with no mode.
                    let read = describe_insights(&router, row.table, index).await;
                    assert_eq!(
                        (
                            reported(&read, "ContributorInsightsStatus"),
                            reported(&read, "ContributorInsightsMode"),
                        ),
                        (json!(DISABLED), Value::Null),
                        "case {case:?}: the refused call writes nothing, got {read}"
                    );
                }
                Answer::Served(status) => {
                    assert!(
                        CONTRIBUTOR_INSIGHTS_STATUS_VALUES.contains(&status),
                        "case {case:?}: the status a disable answers is a declared member, got \
                         {status:?} against {CONTRIBUTOR_INSIGHTS_STATUS_VALUES:?}"
                    );
                    assert_eq!(
                        (
                            code,
                            reported(&body, "ContributorInsightsStatus"),
                            reported(&body, "ContributorInsightsMode"),
                        ),
                        (
                            200,
                            json!(status),
                            row.configured.map_or(Value::Null, |mode| json!(mode)),
                        ),
                        "case {case:?}: the served disable answers the status its state derives \
                         with the configuration in force, got {code} with {body}"
                    );
                    // The reader agrees with that answer: the same member, or the settled one of
                    // the same direction once the clock has made the move due — never the status
                    // of the opposite direction, and never a regression from a settled answer
                    // back to the transitional one.
                    let read = describe_insights(&router, row.table, index).await;
                    let reading = reported(&read, "ContributorInsightsStatus");
                    let agrees = if status == DISABLED {
                        reading == json!(DISABLED)
                    } else {
                        reading == json!(DISABLING) || reading == json!(DISABLED)
                    };
                    assert!(
                        agrees,
                        "case {case:?}: a read reports the status the call answered or the \
                         settled one of the same direction, got {read} after {status:?}"
                    );
                }
            }
        }
    }
}

/// RULE: the mode the disabling request names is no part of the status it is answered — the
/// status comes from the state, so a repeat disable of a resource with nothing left to tear down
/// answers the settled member whichever mode it names.
#[tokio::test]
async fn the_mode_a_repeated_disable_names_does_not_change_the_status_it_earns() {
    let router = emulator();
    const TABLE: &str = "InsightsDerivedModes";
    create_table(&router, TABLE, &[INDEX]).await;
    describe_when_active(&router, "the table is made", TABLE).await;

    for (resource, index) in resources() {
        // Turn the insights on, tear them down, and wait both moves out: the resource now has
        // nothing left to tear down, and the configuration an enable wrote is still in force.
        set_insights(&router, TABLE, index, "ENABLE", Some(NARROWER_MODE)).await;
        insights_when(&router, resource, TABLE, index, "ENABLED").await;
        set_insights(&router, TABLE, index, "DISABLE", None).await;
        insights_when(&router, resource, TABLE, index, DISABLED).await;

        for (mode_case, mode) in [
            ("naming no mode", None),
            ("naming the mode in force", Some(NARROWER_MODE)),
            ("naming the other mode of the catalog", Some(WIDER_MODE)),
        ] {
            let (code, body) = disable(&router, TABLE, index, mode).await;
            assert_eq!(
                (
                    code,
                    reported(&body, "ContributorInsightsStatus"),
                    reported(&body, "ContributorInsightsMode"),
                ),
                (200, json!(DISABLED), json!(NARROWER_MODE)),
                "case {resource}, {mode_case}: a disable with nothing left to tear down answers \
                 the settled member with the configuration in force, got {code} with {body}"
            );
        }
    }
}

/// RULE: the status never regresses — a repeat disable issued while the first one's move is
/// still owed answers a member of its own direction, and a read after it never reports the
/// transitional one once the call has answered the settled one.
#[tokio::test]
async fn a_repeated_disable_never_regresses_the_status_a_reader_sees() {
    let router = emulator();
    const TABLE: &str = "InsightsDerivedInFlight";
    create_table(&router, TABLE, &[INDEX]).await;
    describe_when_active(&router, "the table is made", TABLE).await;

    for (resource, index) in resources() {
        set_insights(&router, TABLE, index, "ENABLE", None).await;
        insights_when(&router, resource, TABLE, index, "ENABLED").await;

        // The disable that performs the teardown answers the transitional member of its
        // direction, the move to the settled one being owed from here.
        let (code, first) = disable(&router, TABLE, index, None).await;
        assert_eq!(
            (code, reported(&first, "ContributorInsightsStatus")),
            (200, json!(DISABLING)),
            "case {resource}: the disable that turns the insights off answers the transitional \
             member of its direction, got {code} with {first}"
        );

        // The SAME disable straight after: whichever member of the disable direction it
        // answers, it is one of the two, and a read after it does not go back.
        let (code, repeated) = disable(&router, TABLE, index, None).await;
        let answered = reported(&repeated, "ContributorInsightsStatus");
        assert!(
            code == 200 && (answered == json!(DISABLING) || answered == json!(DISABLED)),
            "case {resource}: a repeated disable is served a member of its own direction, got \
             {code} with {repeated}"
        );
        let read = describe_insights(&router, TABLE, index).await;
        let reading = reported(&read, "ContributorInsightsStatus");
        let agrees = if answered == json!(DISABLED) {
            reading == json!(DISABLED)
        } else {
            reading == json!(DISABLING) || reading == json!(DISABLED)
        };
        assert!(
            agrees,
            "case {resource}: the status a reader sees never regresses from the one the call \
             answered, got {read} after {answered}"
        );

        // And the clock still settles the resource off, so the repeat left the owed move where
        // it belongs rather than cancelling it.
        let settled = insights_when(&router, resource, TABLE, index, DISABLED).await;
        assert_eq!(
            reported(&settled, "ContributorInsightsStatus"),
            json!(DISABLED),
            "case {resource}: the clock settles the resource off, got {settled}"
        );
    }
}
