// SPDX-License-Identifier: CC0-1.0

//! The refusal of a REPORT DELIVERY FORMAT a report cannot be delivered in, on
//! every operation that reads a report plan's delivery channel.
//!
//! The rule under test: a `ReportDeliveryChannel.Formats` entry outside the
//! published set is refused 400 `InvalidParameterValueException` whose message
//! states the rejected format value and the formats a report CAN be delivered in
//! — "The format of your reports: CSV, JSON, or both" (model doc for
//! `ReportDeliveryChannel$Formats`) — rather than a sentence naming only the
//! input member, and the refusal writes nothing.
//!
//! The cases span the class along the value and the list: the rejected entry is
//! an unknown format, a published one in the wrong case, one spelled with
//! surrounding whitespace, the empty string, and an entry that follows a
//! published one in the list; and each is driven through BOTH operations that
//! read a delivery channel — the create and the update — since the two share one
//! reading of a report plan body. The published formats themselves are the
//! accepted rows, so the sentence is shown to be the refusal of an unpublished
//! value and not of every list.
//!
//! Every case drives real HTTP through the router; the harness and the
//! report-plan helpers are the shared ones in `vault_and_backup_job.rs` and
//! `report_plan.rs`.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::report_plan::{at, create_plan, describe_plan, read_plan, REPORT_TEMPLATES};
use crate::vault_and_backup_job::{call, error_code, router, string_at};

/// The formats a report CAN be delivered in: "The format of your reports: CSV,
/// JSON, or both" (model doc for `ReportDeliveryChannel$Formats`).
const PUBLISHED_FORMATS: [&str; 2] = ["CSV", "JSON"];

/// The bucket every case's reports are delivered to.
const BUCKET: &str = "audit-reports";

/// `PUT /audit/report-plans/{ReportPlanName}` — `UpdateReportPlan`'s HTTP
/// binding (`smithy_query` operation `UpdateReportPlan`).
async fn update_plan(router: &MultiServiceRouter, name: &str, body: &Value) -> (u16, Value) {
    call(
        router,
        "PUT",
        &format!("/audit/report-plans/{name}"),
        Some(&body.to_string()),
    )
    .await
}

/// The sentence a rejected delivery format is refused with: fixed text around
/// the offending value, then the clause naming the accepted formats.
fn expected_message(rejected: &str) -> String {
    format!(
        "Invalid delivery format {rejected}. \
         Choose one or both of the valid formats, JSON and/or CSV."
    )
}

/// The create body of the plan an update case rewrites: delivered as `CSV`, so
/// what a refused update leaves behind is read against a known starting point.
fn create_body(name: &str) -> Value {
    json!({
        "ReportPlanName": name,
        "ReportDeliveryChannel": {"S3BucketName": BUCKET, "Formats": [PUBLISHED_FORMATS[0]]},
        "ReportSetting": {"ReportTemplate": REPORT_TEMPLATES[2]},
    })
}

/// The rows: each is (the case, the `Formats` list the request carries, the
/// entry the refusal has to state). The rejected entry is the FIRST list entry
/// that is no published format, which is what the sentence quotes.
fn rejected_cases() -> Vec<(&'static str, Value, &'static str)> {
    vec![
        ("a format nothing publishes", json!(["XML"]), "XML"),
        ("another unpublished format", json!(["PARQUET"]), "PARQUET"),
        (
            "a published format in the wrong case",
            json!(["json"]),
            "json",
        ),
        (
            "a published format with surrounding whitespace",
            json!([" CSV "]),
            " CSV ",
        ),
        ("the empty string as a format", json!([""]), ""),
        (
            "an unpublished entry following a published one",
            json!([PUBLISHED_FORMATS[0], "AVRO"]),
            "AVRO",
        ),
        (
            "both published formats followed by an unpublished one",
            json!([PUBLISHED_FORMATS[0], PUBLISHED_FORMATS[1], "HTML"]),
            "HTML",
        ),
    ]
}

/// The one refusal shape every row expects, on whichever operation produced it:
/// 400 `InvalidParameterValueException`, the delivery-format sentence quoting
/// the rejected entry, and the member in `Context`.
fn assert_format_refusal(case: &str, operation: &str, rejected: &str, status: u16, body: &Value) {
    assert_eq!(
        (
            status,
            error_code(body).as_str(),
            string_at(body, "Message").as_str(),
            string_at(body, "Context").as_str(),
        ),
        (
            400,
            "InvalidParameterValueException",
            expected_message(rejected).as_str(),
            "Formats",
        ),
        "case {case:?} on {operation}: expected the refusal to state the rejected \
         format {rejected:?} and the accepted formats, got {status} {body:?}"
    );
}

/// `CreateReportPlan` refuses an unpublished delivery format with the
/// delivery-format sentence, and stores nothing for the plan it refused.
#[tokio::test]
async fn a_create_naming_an_unpublished_delivery_format_states_the_rejected_format() {
    for (case, listed, rejected) in rejected_cases() {
        let router = router();
        let name = "report_format_create";
        let mut body = create_body(name);
        body["ReportDeliveryChannel"]["Formats"] = listed;

        let (status, refused) = create_plan(&router, &body).await;
        assert_format_refusal(case, "CreateReportPlan", rejected, status, &refused);

        let (status, read) = describe_plan(&router, name).await;
        assert_eq!(
            (status, error_code(&read).as_str()),
            (400, "ResourceNotFoundException"),
            "case {case:?}: a refused create stores nothing, got {status} {read:?}"
        );
    }
}

/// `UpdateReportPlan` refuses an unpublished delivery format with the same
/// sentence, leaves the stored channel as it was, and still applies a later
/// update naming a published format.
#[tokio::test]
async fn an_update_naming_an_unpublished_delivery_format_states_the_rejected_format() {
    for (case, listed, rejected) in rejected_cases() {
        let router = router();
        let name = "report_format_update";
        let (status, created) = create_plan(&router, &create_body(name)).await;
        assert_eq!(
            status, 200,
            "case {case:?}: setup: expected CreateReportPlan 200, got {status} {created:?}"
        );

        let update = json!({"ReportDeliveryChannel": {"S3BucketName": BUCKET, "Formats": listed}});
        let (status, refused) = update_plan(&router, name, &update).await;
        assert_format_refusal(case, "UpdateReportPlan", rejected, status, &refused);

        // The refusal wrote nothing: the plan still delivers in the format its
        // create stored.
        let (status, read) = describe_plan(&router, name).await;
        let stored = read_plan(&read);
        assert_eq!(
            (status, at(&stored, "ReportDeliveryChannel")),
            (
                200,
                json!({"S3BucketName": BUCKET, "Formats": [PUBLISHED_FORMATS[0]]}),
            ),
            "case {case:?}: a refused update must leave the channel as it was, \
             got {status} {read:?}"
        );

        // A published format IS applied afterwards, and the setting the update
        // does not name is still the one the create stored.
        let applied = json!({
            "ReportDeliveryChannel": {"S3BucketName": BUCKET, "Formats": [PUBLISHED_FORMATS[1]]},
        });
        let (status, updated) = update_plan(&router, name, &applied).await;
        assert_eq!(
            status, 200,
            "case {case:?}: a published format must be applied, got {status} {updated:?}"
        );
        let (status, read) = describe_plan(&router, name).await;
        let stored = read_plan(&read);
        assert_eq!(
            (
                status,
                at(&stored, "ReportDeliveryChannel"),
                string_at(&at(&stored, "ReportSetting"), "ReportTemplate"),
            ),
            (
                200,
                json!({"S3BucketName": BUCKET, "Formats": [PUBLISHED_FORMATS[1]]}),
                REPORT_TEMPLATES[2].to_string(),
            ),
            "case {case:?}: the applied update must be readable with the stored \
             template preserved, got {status} {read:?}"
        );
    }
}

/// The published formats are not refused: each of them, alone and together, is
/// accepted by both operations, so the sentence above refuses an unpublished
/// VALUE rather than every list a request carries.
#[tokio::test]
async fn the_published_delivery_formats_are_accepted_by_both_operations() {
    let accepted: Vec<(&str, Value)> = vec![
        ("the default format alone", json!([PUBLISHED_FORMATS[0]])),
        ("the other format alone", json!([PUBLISHED_FORMATS[1]])),
        (
            "both published formats",
            json!([PUBLISHED_FORMATS[0], PUBLISHED_FORMATS[1]]),
        ),
        (
            "both published formats, reversed",
            json!([PUBLISHED_FORMATS[1], PUBLISHED_FORMATS[0]]),
        ),
    ];
    for (case, listed) in accepted {
        let router = router();
        let name = "report_format_ok";
        let mut body = create_body(name);
        body["ReportDeliveryChannel"]["Formats"] = listed.clone();
        let (status, created) = create_plan(&router, &body).await;
        assert_eq!(
            status, 200,
            "case {case:?}: a published format must be accepted by the create, \
             got {status} {created:?}"
        );
        let (status, read) = describe_plan(&router, name).await;
        assert_eq!(
            (status, at(&read_plan(&read), "ReportDeliveryChannel")),
            (200, json!({"S3BucketName": BUCKET, "Formats": listed.clone()})),
            "case {case:?}: the create must store the formats it listed, got {status} {read:?}"
        );

        let update = json!({"ReportDeliveryChannel": {"S3BucketName": BUCKET, "Formats": listed}});
        let (status, updated) = update_plan(&router, name, &update).await;
        assert_eq!(
            status, 200,
            "case {case:?}: a published format must be accepted by the update, \
             got {status} {updated:?}"
        );
    }
}
