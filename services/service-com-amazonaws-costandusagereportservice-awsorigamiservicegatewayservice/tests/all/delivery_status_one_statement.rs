// SPDX-License-Identifier: CC0-1.0

//! The delivery-status rule is stated ONCE, and that one statement is what every read of a
//! report definition serves.
//!
//! The rule lives on the helper that implements it — `cur::state::StoredReport::delivery_status`
//! — and this suite asserts the wire against that helper rather than against prose repeated
//! here: whatever the helper computes for a stored record is the `ReportStatus`
//! `DescribeReportDefinitions` states for that record, after each of the calls the suites of
//! this target read a definition back after (`service_populated_read_back.rs`,
//! `delivery_status_on_every_read.rs`, `reported_definition_round_trip.rs`). So the single
//! statement and the served behaviour cannot drift apart: a change to the helper that stopped
//! stating the dictionary, or stated different values, fails here.
//!
//! The rows span what the rule generalises over: the delivery history recorded against the
//! report (none, and every value of the modelled `LastStatus` catalog at a different instant,
//! taken from the shared table) and the call the read follows (no call at all, a create, an
//! update replaying the reported definition, a tagging, and a delete of another report).

use serde_json::{json, Value};

use service_com_amazonaws_costandusagereportservice_awsorigamiservicegatewayservice as cur;

use cur::ops::types::ReportStatus;

use super::report_definition_lifecycle::{
    at_epoch_seconds, error_code, minimal_definition, recorded_deliveries, stored_report_at, Cur,
};

/// The report whose delivery status every row asserts.
const SUBJECT: &str = "status-subject";

/// A second report the account holds, so the calls that need another report — a create and a
/// delete — leave the subject alone.
const BYSTANDER: &str = "status-bystander";

/// The call a read of the subject is driven after: one from each suite that reads a
/// definition back, so the one statement of the rule is exercised through an operation from
/// each of them.
#[derive(Clone, Copy, Debug)]
enum Call {
    /// A read of a seeded account with no call before it.
    Nothing,
    /// `PutReportDefinition` of a further report.
    Create,
    /// `ModifyReportDefinition` replaying the definition the read just reported, without the
    /// member the service fills for itself.
    ReplayReportedDefinition,
    /// `TagResource` on the subject.
    Tag,
    /// `DeleteReportDefinition` of the other report the account holds.
    Delete,
}

/// The modelled `ReportStatus` as the wire states it: the shape's two members
/// (`smithy_query(shape="ReportStatus")`), holding the values the one statement of the rule
/// computed for the stored record.
fn as_wire(status: &ReportStatus) -> Value {
    json!({
        "lastDelivery": status.last_delivery,
        "lastStatus": status.last_status,
    })
}

/// The definition `report_name` is reported as, out of a whole read of the account.
async fn reported(cur: &Cur, report_name: &str) -> Value {
    cur.describe_all()
        .await
        .into_iter()
        .find(|listed| listed["ReportName"] == json!(report_name))
        .unwrap_or(Value::Null)
}

/// Make `call` and assert the service took it, so a row never asserts the read-back of a
/// call that was refused.
async fn drive(cur: &Cur, call: Call, case: &str) {
    let (operation, request) = match call {
        Call::Nothing => return,
        Call::Create => (
            "PutReportDefinition",
            json!({ "ReportDefinition": minimal_definition("status-created") }),
        ),
        Call::ReplayReportedDefinition => {
            let mut replayed = reported(cur, SUBJECT).await;
            replayed
                .as_object_mut()
                .expect("a report definition is an object")
                .remove("ReportStatus");
            (
                "ModifyReportDefinition",
                json!({ "ReportName": SUBJECT, "ReportDefinition": replayed }),
            )
        }
        Call::Tag => (
            "TagResource",
            json!({
                "ReportName": SUBJECT,
                "Tags": [{ "Key": "team", "Value": "fin" }],
            }),
        ),
        Call::Delete => (
            "DeleteReportDefinition",
            json!({ "ReportName": BYSTANDER }),
        ),
    };
    let (status, body) = cur.call(operation, &request).await;
    assert_eq!(
        (status, error_code(&body)),
        (200, "<no __type>"),
        "case {case:?}: expected {operation} to be taken, got {status} {body:?}"
    );
}

#[tokio::test]
async fn every_read_states_the_delivery_status_the_one_shared_helper_computes() {
    for (history, delivery) in recorded_deliveries() {
        for call in [
            Call::Nothing,
            Call::Create,
            Call::ReplayReportedDefinition,
            Call::Tag,
            Call::Delete,
        ] {
            let case = format!("{history} / {call:?}");
            let cur = Cur::new();
            let stored =
                stored_report_at(SUBJECT, at_epoch_seconds(1_767_225_600), delivery.clone());
            // The one statement of the rule, computed for this very record: the read must
            // state exactly this, whatever call it follows.
            let expected = as_wire(&stored.delivery_status());
            cur.seed(vec![
                stored,
                stored_report_at(BYSTANDER, at_epoch_seconds(0), None),
            ]);

            drive(&cur, call, &case).await;

            let served = reported(&cur, SUBJECT).await;
            assert_eq!(
                served.get("ReportStatus").cloned(),
                Some(expected.clone()),
                "case {case:?}: expected the delivery status {expected:?} the shared helper \
                 computes for the stored record, got {served:?}"
            );
        }
    }
}
