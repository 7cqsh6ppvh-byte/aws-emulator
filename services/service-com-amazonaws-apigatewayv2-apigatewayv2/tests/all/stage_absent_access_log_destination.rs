// SPDX-License-Identifier: CC0-1.0

//! The SENTENCE a stage operation refuses an access-log destination with when the log group it
//! names is not there.
//!
//! The rule under test, one level above the recorded case:
//!
//! > A stage operation that is asked to configure access logging into a CloudWatch Logs log
//! > group the account does not hold cannot enable that logging, and says so: HTTP 404
//! > `NotFoundException` (`smithy_query(query="operation",
//! > operation="CreateStage,UpdateStage")`) whose message states that logging cannot be
//! > enabled and NAMES the destination it could not be enabled to — the log group the
//! > request's `DestinationArn` named, read off that ARN — so a caller can tell this refusal
//! > from every other `NotFoundException` these operations answer and can see WHICH
//! > destination is missing. The refusal is total: the stage carries no `AccessLogSettings`
//! > afterwards and the refused call creates no log group.
//!
//! Only a cross-service suite can pin it: whether a log group exists is CloudWatch Logs' fact,
//! so each row's group is created (or not) through that service's own `CreateLogGroup` on one
//! engine, and what the account holds afterwards is read back through its own
//! `DescribeLogGroups`, as `core/router/src/lib.rs` mounts the two services.
//!
//! The rows differ along what the rule generalises over: the OPERATION that configures the
//! settings, the NAME of the destination group (a path-like name, a deeper one, one carrying
//! each of the characters a log group name may carry, one with no leading separator), the FORM
//! of the ARN (the group alone, and the published form naming everything under it), and
//! whether the account holds the group at all — the last of which is the contrast row the
//! sentence must NOT be answered for.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::api_lifecycle::error_code;
use crate::http_api_access_logging::{create_log_group, emulator, log_group_arn, logs};
use crate::http_api_backend_dispatch::control;

/// The error code these operations declare for a resource the request named and nothing holds.
const NOT_FOUND: &str = "NotFoundException";

/// A format that identifies the request, so every row is judged on its DESTINATION rather than
/// on the format requirement.
const FORMAT: &str = r#"{"rid":"$context.requestId"}"#;

/// The stage every row configures.
const STAGE: &str = "prod";

/// How API Gateway refuses a destination whose log group is not there: the fixed sentence,
/// whose one variable part is the log group the request pointed at.
///
/// `pub(crate)` so the sibling suite that admits settings
/// ([`crate::stage_access_log_destination_admission`]) asserts the same sentence from one
/// spelling rather than keeping a second copy of it.
pub(crate) fn absent_destination(group: &str) -> String {
    format!("Cannot enable logging. LogDestination: {group} does not exist")
}

/// The message a refusal carries.
fn message(body: &Value) -> String {
    body.get("message")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// Which operation a row configures the settings through.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Through {
    Create,
    Update,
}

/// One row: the log group the destination names, whether the account holds it, and how the ARN
/// spells it.
struct Row {
    case: &'static str,
    group: &'static str,
    /// Whether the account holds that group, created through CloudWatch Logs itself.
    held: bool,
    /// Whether the ARN names everything under the group, which is the form
    /// `DescribeLogGroups` reports a group's ARN in.
    everything_under: bool,
}

/// The rows. Every group name is one CloudWatch Logs can hold — letters, numbers and the
/// characters `. - _ / #`, as the tree's one statement of that rule carries it
/// (`service_common::cloudwatch_logs::log_group_name_requirement`) — so a row is about the
/// destination's EXISTENCE rather than about its spelling.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a path-like name no group was created under",
            group: "/apigwv2/absent-access-logs",
            held: false,
            everything_under: false,
        },
        Row {
            case: "a deeper name, which is a different destination and a different sentence",
            group: "/aws-vended/apigwv2/stage/absent",
            held: false,
            everything_under: false,
        },
        Row {
            case: "a name carrying each character a log group name may carry",
            group: "/apigwv2.absent-group_1/#alpha",
            held: false,
            everything_under: false,
        },
        Row {
            case: "a name with no leading separator",
            group: "apigwv2-absent-group",
            held: false,
            everything_under: false,
        },
        Row {
            case: "the published form naming everything under a group nothing created",
            group: "/apigwv2/absent-under-everything",
            held: false,
            everything_under: true,
        },
        Row {
            case: "a group the account holds, which is no refusal at all",
            group: "/apigwv2/held-access-logs",
            held: true,
            everything_under: false,
        },
    ]
}

/// The destination ARN a row names.
fn destination(row: &Row) -> String {
    let arn = log_group_arn(row.group);
    if row.everything_under {
        format!("{arn}:*")
    } else {
        arn
    }
}

/// Create one HTTP api and answer its `ApiId`.
async fn given_api(emulator: &MultiServiceRouter, case: &str) -> String {
    let (status, api) = control(
        emulator,
        "POST",
        "/v2/apis",
        Some(json!({ "name": "absent-access-log-destination", "protocolType": "HTTP" })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: CreateApi must answer 201, got {status} {api}"
    );
    api.get("apiId")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// Configure `settings` on a stage of a fresh api through `operation`, and answer the
/// `(status, body)` of that call beside the `AccessLogSettings` the stage carries afterwards.
///
/// The stage a patch configures is created with NO settings, so "the stage carries none"
/// is what a refused patch and a refused create look like alike.
async fn configured(
    emulator: &MultiServiceRouter,
    case: &str,
    operation: Through,
    settings: Value,
) -> (u16, Value, Value) {
    let api_id = given_api(emulator, case).await;
    let answered = match operation {
        Through::Create => {
            control(
                emulator,
                "POST",
                &format!("/v2/apis/{api_id}/stages"),
                Some(json!({ "stageName": STAGE, "accessLogSettings": settings })),
            )
            .await
        }
        Through::Update => {
            let (status, created) = control(
                emulator,
                "POST",
                &format!("/v2/apis/{api_id}/stages"),
                Some(json!({ "stageName": STAGE })),
            )
            .await;
            assert_eq!(
                status, 201,
                "case {case:?}: the stage to patch must be created, got {status} {created}"
            );
            control(
                emulator,
                "PATCH",
                &format!("/v2/apis/{api_id}/stages/{STAGE}"),
                Some(json!({ "accessLogSettings": settings })),
            )
            .await
        }
    };
    // Read the stage back through the reader a client would use, so what it CARRIES is the
    // store's answer rather than the write's.
    let (status, stored) = control(
        emulator,
        "GET",
        &format!("/v2/apis/{api_id}/stages/{STAGE}"),
        None,
    )
    .await;
    let carried = if status == 200 {
        stored
            .get("accessLogSettings")
            .cloned()
            .unwrap_or(Value::Null)
    } else {
        // A stage no create minted answers 404, which carries no settings at all.
        Value::Null
    };
    (answered.0, answered.1, carried)
}

/// Whether CloudWatch Logs holds a log group of exactly `group`, read through its own
/// `DescribeLogGroups` — the owner of log groups is what says whether one exists.
async fn account_holds(emulator: &MultiServiceRouter, case: &str, group: &str) -> bool {
    let (status, body) = logs(
        emulator,
        "DescribeLogGroups",
        json!({ "logGroupNamePrefix": group }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: DescribeLogGroups must answer 200, got {status} {body}"
    );
    body.get("logGroups")
        .and_then(Value::as_array)
        .is_some_and(|groups| {
            groups
                .iter()
                .any(|held| held.get("logGroupName").and_then(Value::as_str) == Some(group))
        })
}

/// Both operations refuse a destination the account does not hold with the sentence that names
/// THAT destination, store nothing, and create no log group; a destination the account holds is
/// configured instead.
#[tokio::test]
async fn an_absent_destination_is_refused_by_the_sentence_that_names_it() {
    let (router, _engine) = emulator();
    for row in rows() {
        if row.held {
            create_log_group(&router, row.group).await;
        }
    }

    for operation in [Through::Create, Through::Update] {
        for row in rows() {
            let case = format!("{operation:?}: {}", row.case);
            let settings = json!({ "destinationArn": destination(&row), "format": FORMAT });
            let (status, body, carried) =
                configured(&router, &case, operation, settings.clone()).await;
            if row.held {
                let served = match operation {
                    Through::Create => 201,
                    Through::Update => 200,
                };
                assert_eq!(
                    status, served,
                    "case {case:?}: expected HTTP {served}, got {status} {body}"
                );
                assert_eq!(
                    carried, settings,
                    "case {case:?}: expected the stage to carry the settings it was \
                     configured with, got {carried}"
                );
                continue;
            }
            assert_eq!(
                status, 404,
                "case {case:?}: expected HTTP 404, got {status} {body}"
            );
            assert_eq!(
                error_code(&body),
                NOT_FOUND,
                "case {case:?}: expected {NOT_FOUND}, got {body}"
            );
            let expected = absent_destination(row.group);
            assert_eq!(
                message(&body),
                expected,
                "case {case:?}: expected the message {expected:?}, got {body}"
            );
            assert_eq!(
                carried,
                Value::Null,
                "case {case:?}: a refused request must leave the stage carrying no access \
                 log settings, got {carried}"
            );
            assert!(
                !account_holds(&router, &case, row.group).await,
                "case {case:?}: the refused call must create no log group, yet CloudWatch \
                 Logs now holds {:?}",
                row.group
            );
        }
    }
}
