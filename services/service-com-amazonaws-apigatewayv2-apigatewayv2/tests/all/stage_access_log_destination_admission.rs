// SPDX-License-Identifier: CC0-1.0

//! Which `AccessLogSettings` a stage operation ADMITS: the format has to identify the request
//! each record is about, and the destination has to be a log group records can reach.
//!
//! The rule under test, one level above the recorded cases:
//!
//! > `CreateStage` and `UpdateStage` configure the same access logging, so both hold an
//! > `AccessLogSettings` to the same requirements and refuse a request that breaks one of them
//! > without storing anything. The `Format` has to identify the request — "the format must
//! > include at least `$context.requestId`", and either identifier of the request satisfies
//! > it, named as a reference rather than as the prefix of a longer member — and a format that
//! > identifies none earns HTTP 400 `BadRequestException` stating the whole requirement with
//! > the rejected format. The `DestinationArn` has to be an ARN: a value that is none earns
//! > the same 400 with API Gateway's unreadable-ARN sentence and the value it was sent. And it
//! > has to name a log group this account holds in the Region the ARN names: one CloudWatch
//! > Logs does not hold is a resource the request named and nothing holds, which is HTTP 404
//! > `NotFoundException` carrying what that service says about such a group.
//!
//! Only a cross-service suite can pin the destination half: whether a log group exists is
//! CloudWatch Logs' fact, not this service's, so every row's group is created (or not) through
//! that service's OWN `CreateLogGroup` on one engine, as `core/router/src/lib.rs` mounts them.
//!
//! The rows differ along what the rule generalises over: the OPERATION that configures the
//! settings, the FORM of the destination (a log group that exists, the published form naming
//! everything under it, a bare name, an ARN of a group nothing created, and settings naming no
//! destination at all), the Region the destination names, and WHICH identifier the format names.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::api_lifecycle::error_code;
use crate::http_api_access_logging::{create_log_group, emulator, log_group_arn};
use crate::http_api_backend_dispatch::control;

/// The Region the harness signs in, which is the one its ARNs name.
const REGION: &str = "us-east-1";

/// The error codes these refusals carry: the client errors `CreateStage` and `UpdateStage`
/// declare for a request the service will not serve
/// (`smithy_query(query="operation", operation="CreateStage,UpdateStage")`).
const BAD_REQUEST: &str = "BadRequestException";
const NOT_FOUND: &str = "NotFoundException";

/// How this service refuses a value an ARN-valued member was set to that is no ARN: its
/// unreadable-ARN sentence, the rule the value broke, and the value the request sent.
fn invalid_arn(value: &str) -> String {
    format!("Invalid ARN specified in the request. ARNs must start with 'arn:': {value}")
}

/// What CloudWatch Logs says about a log group it does not hold, which the refusal of a
/// destination naming one relays — the owner of log groups answers whether a group exists, so
/// its sentence is what a caller is told.
const ABSENT_GROUP_MESSAGE: &str = "The specified log group does not exist.";

/// A format that identifies the request, for the rows that are about the DESTINATION.
const FORMAT: &str = r#"{"rid":"$context.requestId"}"#;

/// The stage every row configures.
const STAGE: &str = "prod";

/// How this service refuses a format that identifies the request by neither identifier: the
/// whole requirement, with the rejected format as its one variable part.
fn format_refusal(format: &str) -> String {
    format!(
        "The following errors are found in Access Log Format: Access Log format must include \
         either $context.requestId or $context.extendedRequestId : '{format}'"
    )
}

/// The message a refusal carries.
fn message(body: &Value) -> String {
    body.get("message")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// Create one HTTP api and answer its `ApiId`.
async fn given_api(emulator: &MultiServiceRouter, case: &str) -> String {
    let (status, api) = control(
        emulator,
        "POST",
        "/v2/apis",
        Some(json!({ "name": "access-log-admission", "protocolType": "HTTP" })),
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

/// Which operation a row configures the settings through.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Through {
    Create,
    Update,
}

/// Configure `settings` on a stage of a fresh api through `operation`, and answer the
/// `(status, body)` of that call beside the settings the stage carries afterwards.
///
/// A row that configures through `UpdateStage` patches a stage that already carries a
/// destination the account holds, so a refusal is observable as the stage keeping THAT
/// configuration rather than as the absence of one.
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
                Some(json!({
                    "stageName": STAGE,
                    "accessLogSettings": {
                        "destinationArn": log_group_arn(HELD_GROUP),
                        "format": FORMAT,
                    },
                })),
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
    // Read back through the reader a client would use, so what the stage CARRIES is the
    // store's answer and not the write's.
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
        // A stage no create minted answers 404, which carries no settings at all.
    } else {
        Value::Null
    };
    (answered.0, answered.1, carried)
}

/// The log group the account holds in every case: created through CloudWatch Logs' own
/// operation, which is what an operator does before pointing a stage at it.
const HELD_GROUP: &str = "/apigwv2/admitted";

/// The group name no row creates, so CloudWatch Logs holds no group under it.
const ABSENT_GROUP: &str = "/apigwv2/never-created";

/// One row: the settings a stage operation carries, and what the service answers.
struct Row {
    case: &'static str,
    settings: Value,
    /// The error code and message of the refusal, or `None` for settings the service stores.
    refused_with: Option<(&'static str, String)>,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a log group the account holds",
            settings: json!({ "destinationArn": log_group_arn(HELD_GROUP), "format": FORMAT }),
            refused_with: None,
        },
        Row {
            case: "the published form naming everything under that group",
            settings: json!({
                "destinationArn": format!("{}:*", log_group_arn(HELD_GROUP)),
                "format": FORMAT,
            }),
            refused_with: None,
        },
        Row {
            case: "a format naming the other identifier of the request",
            settings: json!({
                "destinationArn": log_group_arn(HELD_GROUP),
                "format": "$context.extendedRequestId $context.status",
            }),
            refused_with: None,
        },
        Row {
            case: "no destination at all, which asks for no delivery",
            settings: json!({ "format": FORMAT }),
            refused_with: None,
        },
        Row {
            case: "a bare log group name, which is no ARN",
            settings: json!({ "destinationArn": HELD_GROUP, "format": FORMAT }),
            refused_with: Some((BAD_REQUEST, invalid_arn(HELD_GROUP))),
        },
        Row {
            case: "a value carrying the ARN's fields without its prefix",
            settings: json!({
                "destinationArn": "aws:logs:us-east-1:000000000000:log-group:/apigwv2/admitted",
                "format": FORMAT,
            }),
            refused_with: Some((
                BAD_REQUEST,
                invalid_arn("aws:logs:us-east-1:000000000000:log-group:/apigwv2/admitted"),
            )),
        },
        Row {
            case: "an ARN naming a log group nothing created",
            settings: json!({ "destinationArn": log_group_arn(ABSENT_GROUP), "format": FORMAT }),
            refused_with: Some((NOT_FOUND, ABSENT_GROUP_MESSAGE.to_string())),
        },
        Row {
            case: "an ARN naming the held group in another Region",
            settings: json!({
                "destinationArn": format!(
                    "arn:aws:logs:eu-west-1:{}:log-group:{HELD_GROUP}",
                    engine::emulator_account_id()
                ),
                "format": FORMAT,
            }),
            refused_with: Some((NOT_FOUND, ABSENT_GROUP_MESSAGE.to_string())),
        },
        Row {
            case: "a format identifying no request",
            settings: json!({
                "destinationArn": log_group_arn(HELD_GROUP),
                "format": r#"{"path":"$context.path","code":"$context.status"}"#,
            }),
            refused_with: Some((
                BAD_REQUEST,
                format_refusal(r#"{"path":"$context.path","code":"$context.status"}"#),
            )),
        },
        Row {
            case: "a format naming a longer member that merely starts with the identifier",
            settings: json!({
                "destinationArn": log_group_arn(HELD_GROUP),
                "format": "$context.requestIdentity.sourceIp",
            }),
            refused_with: Some((
                BAD_REQUEST,
                format_refusal("$context.requestIdentity.sourceIp"),
            )),
        },
    ]
}

/// Both operations hold the settings to both requirements, and a refused request leaves the
/// stage with the configuration it had.
#[tokio::test]
async fn both_stage_operations_admit_only_settings_that_could_deliver() {
    let (router, _engine) = emulator();
    create_log_group(&router, HELD_GROUP).await;

    for operation in [Through::Create, Through::Update] {
        for row in rows() {
            let case = format!("{operation:?}: {}", row.case);
            let (status, body, carried) =
                configured(&router, &case, operation, row.settings.clone()).await;
            let Some((code, expected)) = row.refused_with.as_ref() else {
                let served = match operation {
                    Through::Create => 201,
                    Through::Update => 200,
                };
                assert_eq!(
                    status, served,
                    "case {case:?}: expected HTTP {served}, got {status} {body}"
                );
                assert_eq!(
                    carried, row.settings,
                    "case {case:?}: expected the stage to carry the settings it was \
                     configured with, got {carried}"
                );
                continue;
            };
            let expected_status = if *code == NOT_FOUND { 404 } else { 400 };
            assert_eq!(
                status, expected_status,
                "case {case:?}: expected HTTP {expected_status}, got {status} {body}"
            );
            assert_eq!(
                error_code(&body),
                *code,
                "case {case:?}: expected {code}, got {body}"
            );
            assert_eq!(
                &message(&body),
                expected,
                "case {case:?}: expected the message {expected:?}, got {body}"
            );
            // Nothing was stored: a refused create minted no stage at all, and a refused
            // patch left the stage pointed at the destination it already had.
            let before = match operation {
                Through::Create => Value::Null,
                Through::Update => json!({
                    "destinationArn": log_group_arn(HELD_GROUP),
                    "format": FORMAT,
                }),
            };
            assert_eq!(
                carried, before,
                "case {case:?}: a refused request must leave the stage as it was, got {carried}"
            );
        }
    }
}

/// The Region a destination names is the Region the group is resolved in, so the same name in
/// two Regions is two destinations: the one whose Region holds the group is admitted and the
/// other is not.
#[tokio::test]
async fn a_destination_is_resolved_in_the_region_its_arn_names() {
    let (router, _engine) = emulator();
    create_log_group(&router, HELD_GROUP).await;
    let case = "the held group, in the Region it was created in";
    let (status, body, carried) = configured(
        &router,
        case,
        Through::Update,
        json!({ "destinationArn": log_group_arn(HELD_GROUP), "format": FORMAT }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200, got {status} {body}"
    );
    assert_eq!(
        carried
            .get("destinationArn")
            .and_then(Value::as_str)
            .unwrap_or_default(),
        log_group_arn(HELD_GROUP),
        "case {case:?}: expected the stage to carry the destination it was given, got {carried}"
    );
    assert!(
        log_group_arn(HELD_GROUP).contains(REGION),
        "case {case:?}: the harness signs in {REGION}, so its ARNs name it, got {}",
        log_group_arn(HELD_GROUP)
    );
}
