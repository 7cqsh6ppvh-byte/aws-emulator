// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for the CloudWatch Logs grant a stage operation needs to CONFIGURE
//! ACCESS LOGGING, over the restJson1 wire.
//!
//! The rule under test: naming a log destination for a stage
//! (`AccessLogSettings$DestinationArn`, "the ARN of the CloudWatch Logs log group to receive
//! access logs") has API Gateway set a CloudWatch Logs DELIVERY to that destination up with
//! the CALLING principal's permissions, so such a request is served only to a caller whose
//! identity-based IAM policies could allow `logs:CreateLogDelivery`. Every other caller has
//! the request REFUSED with the modelled `BadRequestException` (HTTP 400) whose message is
//! this service's own sentence — it could not enable logging for the caller — followed by the
//! IAM denial relayed — the calling principal, the withheld action and which of IAM's rules
//! withheld it — and the stage is left exactly as it was. A request that names no destination
//! asks for no delivery, so it needs no CloudWatch Logs grant at all.
//!
//! The decision is the real one: the principals below are made with IAM's and STS's OWN
//! operations over the same engine (`CreateRole` + `PutRolePolicy` + `AssumeRole`), so the
//! documents this service reads are the ones those services wrote — the shared harness
//! [`crate::portal_identity_authorization::Emulator`] builds.
//!
//! The rows span what the rule generalises over: the OPERATION that configures the logging
//! (`CreateStage` and `UpdateStage`, which configure the same delivery), what the caller's
//! documents say (nothing at all, this service's own actions alone, the delivery action on
//! every resource, a namespace wildcard, an every-action wildcard, the action spelled in
//! another case, another CloudWatch Logs action, and a grant beside an explicit deny of it),
//! the kind of principal (an assumed-role session, the account's own published credential),
//! and whether the settings name a destination at all. The recorded case that filed the issue
//! — `UpdateStage` with access log settings as a session holding this service's stage actions
//! alone — is ONE row.

use serde_json::{json, Value};

use crate::portal_identity_authorization::{Emulator, Reply, ACCOUNT_KEY, REGION};

/// The CloudWatch Logs action creating a stage's log delivery takes, as an IAM policy names
/// it (CloudWatch Logs' own `CreateLogDelivery` under the `logs` action namespace).
const DELIVERY_ACTION: &str = "logs:CreateLogDelivery";

/// The error code every refusal of this gate carries: the only client error `CreateStage` and
/// `UpdateStage` declare for a request the service will not serve
/// (`smithy_query(query="operation", operation="CreateStage,UpdateStage")`).
const BAD_REQUEST: &str = "BadRequestException";

/// The reason clause of a refusal no readable identity-based document allows — IAM's default
/// deny.
const NO_POLICY_ALLOWS: &str =
    "because no identity-based policy allows the logs:CreateLogDelivery action";

/// The reason clause of a refusal an explicit `Deny` in the caller's own documents withheld.
const EXPLICIT_DENY: &str = "with an explicit deny in an identity-based policy";

/// An access log format selecting the request id every format must name ("the format must
/// include at least $context.requestId", `AccessLogSettings$Format`).
const FORMAT: &str = "{\"rid\":\"$context.requestId\"}";

/// What this gate answered a row with: the call was served, or refused with this reason
/// clause.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Expect {
    Served,
    Refused(&'static str),
}

/// A policy document carrying `statements`.
fn policy(statements: &[String]) -> String {
    format!(
        "{{\"Version\":\"2012-10-17\",\"Statement\":[{}]}}",
        statements.join(",")
    )
}

/// One statement of a policy document.
fn statement(effect: &str, action: &str, resource: &str) -> String {
    format!(
        "{{\"Effect\":\"{effect}\",\"Action\":\"{action}\",\"Resource\":\"{resource}\"}}"
    )
}

/// A document allowing `action` on every resource.
fn allowing(action: &str) -> String {
    policy(&[statement("Allow", action, "*")])
}

/// The log group a stage's access logs are delivered to, named the way
/// `AccessLogSettings$DestinationArn` takes it.
fn destination(group: &str) -> String {
    format!(
        "arn:aws:logs:{REGION}:{}:log-group:{group}",
        ::engine::emulator_account_id()
    )
}

/// The `AccessLogSettings` a request carries: a destination (when it names one) and a format.
fn settings(group: Option<&str>) -> Value {
    match group {
        Some(group) => json!({ "destinationArn": destination(group), "format": FORMAT }),
        None => json!({ "format": FORMAT }),
    }
}

/// The sentence API Gateway states the refusal in ahead of IAM's: the job it could not carry
/// out on the caller's behalf.
const LOGGING_NOT_ENABLED: &str = "Insufficient permissions to enable logging.";

/// The IAM sentence a refusal relays, for a principal and the rule that withheld the action.
///
/// It names NO resource: creating a log delivery is an account-level CloudWatch Logs action,
/// so there is no resource for the sentence to name.
fn relayed(principal: &str, reason: &str) -> String {
    format!("User: {principal} is not authorized to perform: {DELIVERY_ACTION} {reason}")
}

/// The whole message a refusal of this gate carries: API Gateway's own sentence and then the
/// relayed IAM one.
fn denial(principal: &str, reason: &str) -> String {
    format!("{LOGGING_NOT_ENABLED} {}", relayed(principal, reason))
}

/// Create one HTTP api with the account's own credential and answer its `ApiId`.
async fn api(emulator: &Emulator, case: &str) -> String {
    let reply = emulator
        .call(
            ACCOUNT_KEY,
            "POST",
            "/v2/apis",
            Some(json!({ "name": "log-delivery-probe", "protocolType": "HTTP" })),
        )
        .await;
    assert_eq!(
        reply.status, 201,
        "case {case:?}: expected 201 from CreateApi, got {} {}",
        reply.status, reply.body
    );
    reply
        .body
        .get("apiId")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: CreateApi answers an apiId, got {}", reply.body))
        .to_string()
}

/// Create one stage of `api_id` with the account's own credential, carrying no access log
/// settings, so the rows below have a stage to patch.
async fn plain_stage(emulator: &Emulator, case: &str, api_id: &str, name: &str) {
    let reply = emulator
        .call(
            ACCOUNT_KEY,
            "POST",
            &format!("/v2/apis/{api_id}/stages"),
            Some(json!({ "stageName": name })),
        )
        .await;
    assert_eq!(
        reply.status, 201,
        "case {case:?}: expected 201 from CreateStage, got {} {}",
        reply.status, reply.body
    );
}

/// Read one stage back with the account's own credential — what a later caller sees.
async fn get_stage(emulator: &Emulator, api_id: &str, name: &str) -> Reply {
    emulator
        .call(
            ACCOUNT_KEY,
            "GET",
            &format!("/v2/apis/{api_id}/stages/{name}"),
            None,
        )
        .await
}

/// One operation that configures access logging: how it is called under `api_id`, and the
/// stage it configures.
struct Configures {
    case: &'static str,
    method: &'static str,
    stage_name: String,
    body: Value,
}

impl Configures {
    /// The two operations that configure a stage's log destination, each naming its own stage
    /// so one row's create cannot collide with its patch.
    fn both(group: &str) -> Vec<Self> {
        vec![
            Configures {
                case: "CreateStage, which configures the destination as it mints the stage",
                method: "POST",
                stage_name: "minted".to_string(),
                body: json!({
                    "stageName": "minted",
                    "accessLogSettings": settings(Some(group))
                }),
            },
            Configures {
                case: "UpdateStage, which configures the destination on a stored stage",
                method: "PATCH",
                stage_name: "patched".to_string(),
                body: json!({ "accessLogSettings": settings(Some(group)) }),
            },
        ]
    }

    /// The path this call is made to under `api_id`.
    fn path(&self, api_id: &str) -> String {
        match self.method {
            "POST" => format!("/v2/apis/{api_id}/stages"),
            _ => format!("/v2/apis/{api_id}/stages/{}", self.stage_name),
        }
    }

    /// The status a SERVED call answers with: the create's modelled 201, the patch's 200.
    fn served_status(&self) -> u16 {
        if self.method == "POST" {
            201
        } else {
            200
        }
    }
}

/// RULE: a request naming a log destination is served only to a caller whose identity-based
/// policies could allow `logs:CreateLogDelivery`, and refused with the relayed IAM denial
/// otherwise — whichever operation configures it.
#[tokio::test]
async fn configuring_a_log_destination_needs_the_delivery_grant() {
    // (case, the role's inline policy, what the gate answers)
    let rows: Vec<(&str, Option<String>, Expect)> = vec![
        (
            "no identity-based policy at all",
            None,
            Expect::Refused(NO_POLICY_ALLOWS),
        ),
        (
            // The recorded case: a deployment session scoped to this service's own actions.
            "this service's own actions alone",
            Some(allowing("apigateway:*")),
            Expect::Refused(NO_POLICY_ALLOWS),
        ),
        (
            "the delivery action on every resource",
            Some(allowing(DELIVERY_ACTION)),
            Expect::Served,
        ),
        (
            "a wildcard over the CloudWatch Logs namespace",
            Some(allowing("logs:*")),
            Expect::Served,
        ),
        (
            "a wildcard over every action there is",
            Some(allowing("*")),
            Expect::Served,
        ),
        (
            // IAM compares action names case-insensitively, so the spelling is not the grant.
            "the delivery action spelled in another case",
            Some(allowing("LOGS:createlogdelivery")),
            Expect::Served,
        ),
        (
            "another CloudWatch Logs action",
            Some(allowing("logs:PutLogEvents")),
            Expect::Refused(NO_POLICY_ALLOWS),
        ),
        (
            "the delivery action beside an explicit deny of it",
            Some(policy(&[
                statement("Allow", "logs:*", "*"),
                statement("Deny", DELIVERY_ACTION, "*"),
            ])),
            Expect::Refused(EXPLICIT_DENY),
        ),
    ];

    for (index, (case, document, expected)) in rows.into_iter().enumerate() {
        let emulator = Emulator::new();
        let principal = emulator
            .assumed_role(&format!("stage-deployer-{index}"), document.as_deref())
            .await;
        let api_id = api(&emulator, case).await;
        let group = format!("probe-group-{index}");
        for operation in Configures::both(&group) {
            if operation.method == "PATCH" {
                plain_stage(&emulator, case, &api_id, &operation.stage_name).await;
            }
            let reply = emulator
                .call(
                    &principal.access_key_id,
                    operation.method,
                    &operation.path(&api_id),
                    Some(operation.body.clone()),
                )
                .await;
            match expected {
                Expect::Served => {
                    assert_eq!(
                        reply.status,
                        operation.served_status(),
                        "case ({case:?}, {:?}): expected {} once the delivery grant is held, \
                         got {} {:?} {}",
                        operation.case,
                        operation.served_status(),
                        reply.status,
                        reply.error_code,
                        reply.body
                    );
                    // The settings are PERSISTED, not just echoed: a later reader reports
                    // them.
                    let stored = get_stage(&emulator, &api_id, &operation.stage_name).await;
                    assert_eq!(
                        stored.body.get("accessLogSettings"),
                        Some(&settings(Some(&group))),
                        "case ({case:?}, {:?}): expected GetStage to report the configured \
                         settings, got {}",
                        operation.case,
                        stored.body
                    );
                }
                Expect::Refused(reason) => {
                    assert_eq!(
                        (reply.status, reply.error_code.as_str()),
                        (400, BAD_REQUEST),
                        "case ({case:?}, {:?}): expected 400 {BAD_REQUEST}, got {} {:?} {}",
                        operation.case,
                        reply.status,
                        reply.error_code,
                        reply.body
                    );
                    assert_eq!(
                        reply.message(),
                        denial(&principal.arn, reason),
                        "case ({case:?}, {:?}): expected API Gateway's own sentence and then \
                         the relayed IAM denial, got {:?}",
                        operation.case,
                        reply.message()
                    );
                }
            }
        }
    }
}

/// RULE: the message of such a refusal LEADS with API Gateway's own sentence — the job it
/// could not carry out for the caller — stated once, and the relayed IAM sentence follows it
/// whole, whichever of IAM's rules withheld the action and whichever operation configured the
/// logging.
#[tokio::test]
async fn the_refusal_leads_with_api_gateways_own_sentence() {
    // (case, the role's inline policy, the reason clause IAM's own sentence closes with)
    let rows: Vec<(&str, Option<String>, &str)> = vec![
        ("no identity-based policy at all", None, NO_POLICY_ALLOWS),
        (
            "this service's own actions alone",
            Some(allowing("apigateway:*")),
            NO_POLICY_ALLOWS,
        ),
        (
            "the delivery action beside an explicit deny of it",
            Some(policy(&[
                statement("Allow", "logs:*", "*"),
                statement("Deny", DELIVERY_ACTION, "*"),
            ])),
            EXPLICIT_DENY,
        ),
    ];

    for (index, (case, document, reason)) in rows.into_iter().enumerate() {
        let emulator = Emulator::new();
        let principal = emulator
            .assumed_role(&format!("stage-logger-{index}"), document.as_deref())
            .await;
        let api_id = api(&emulator, case).await;
        for operation in Configures::both(&format!("sentence-group-{index}")) {
            if operation.method == "PATCH" {
                plain_stage(&emulator, case, &api_id, &operation.stage_name).await;
            }
            let reply = emulator
                .call(
                    &principal.access_key_id,
                    operation.method,
                    &operation.path(&api_id),
                    Some(operation.body.clone()),
                )
                .await;
            let message = reply.message();
            let lead = format!("{LOGGING_NOT_ENABLED} ");
            let tail = message.strip_prefix(&lead);
            assert_eq!(
                tail,
                Some(relayed(&principal.arn, reason).as_str()),
                "case ({case:?}, {:?}): expected {lead:?} and then IAM's own sentence, got {:?}",
                operation.case,
                message
            );
            let stated = message.matches(LOGGING_NOT_ENABLED).count();
            assert_eq!(
                stated, 1,
                "case ({case:?}, {:?}): expected API Gateway's sentence stated once, got it \
                 {stated} times in {message:?}",
                operation.case
            );
        }
    }
}

/// RULE: a refused request leaves the stage exactly as it was — the create mints nothing and
/// the patch rewrites nothing, including the members it carried beside the settings.
#[tokio::test]
async fn a_refused_request_configures_nothing() {
    let case = "a session holding this service's actions alone";
    let emulator = Emulator::new();
    let principal = emulator
        .assumed_role("stage-deployer", Some(&allowing("apigateway:*")))
        .await;
    let api_id = api(&emulator, case).await;
    plain_stage(&emulator, case, &api_id, "patched").await;
    let before = get_stage(&emulator, &api_id, "patched").await;

    let refused = emulator
        .call(
            &principal.access_key_id,
            "PATCH",
            &format!("/v2/apis/{api_id}/stages/patched"),
            Some(json!({
                "accessLogSettings": settings(Some("probe-group")),
                "description": "logging on"
            })),
        )
        .await;
    assert_eq!(
        (refused.status, refused.error_code.as_str()),
        (400, BAD_REQUEST),
        "case {case:?}: expected 400 {BAD_REQUEST} from UpdateStage, got {} {:?} {}",
        refused.status,
        refused.error_code,
        refused.body
    );
    let after = get_stage(&emulator, &api_id, "patched").await;
    assert_eq!(
        after.body, before.body,
        "case {case:?}: expected the refused patch to leave the stage unchanged, got {} \
         where it was {}",
        after.body, before.body
    );

    let refused_create = emulator
        .call(
            &principal.access_key_id,
            "POST",
            &format!("/v2/apis/{api_id}/stages"),
            Some(json!({
                "stageName": "minted",
                "accessLogSettings": settings(Some("probe-group"))
            })),
        )
        .await;
    assert_eq!(
        (refused_create.status, refused_create.error_code.as_str()),
        (400, BAD_REQUEST),
        "case {case:?}: expected 400 {BAD_REQUEST} from CreateStage, got {} {:?} {}",
        refused_create.status,
        refused_create.error_code,
        refused_create.body
    );
    let missing = get_stage(&emulator, &api_id, "minted").await;
    assert_eq!(
        missing.status, 404,
        "case {case:?}: expected the refused create to mint no stage, got {} {}",
        missing.status, missing.body
    );
}

/// RULE: settings that name NO destination ask for no delivery, so they need no CloudWatch
/// Logs grant — and neither does any other member of the same request.
#[tokio::test]
async fn settings_naming_no_destination_need_no_delivery_grant() {
    // (case, the request body, the stage it configures)
    let rows: Vec<(&str, Value, &str)> = vec![
        (
            "a settings block carrying a format alone",
            json!({ "accessLogSettings": settings(None) }),
            "format-only",
        ),
        (
            "a patch carrying no settings at all",
            json!({ "description": "no logging asked for" }),
            "no-settings",
        ),
    ];
    let emulator = Emulator::new();
    let principal = emulator
        .assumed_role("stage-editor", Some(&allowing("apigateway:*")))
        .await;
    let api_id = api(&emulator, "settings naming no destination").await;
    for (case, body, stage_name) in rows {
        plain_stage(&emulator, case, &api_id, stage_name).await;
        let reply = emulator
            .call(
                &principal.access_key_id,
                "PATCH",
                &format!("/v2/apis/{api_id}/stages/{stage_name}"),
                Some(body),
            )
            .await;
        assert_eq!(
            reply.status, 200,
            "case {case:?}: expected 200 from UpdateStage, got {} {:?} {}",
            reply.status, reply.error_code, reply.body
        );
    }
}

/// RULE: the refusal names the request's OWN caller, so two sessions refused the same action
/// are each blamed by their own session ARN — and the account's own published credential,
/// which holds no IAM policies, is served.
#[tokio::test]
async fn the_refusal_names_the_requests_own_caller() {
    let emulator = Emulator::new();
    let api_id = api(&emulator, "the caller a refusal names").await;
    let first = emulator
        .assumed_role("deployer-one", Some(&allowing("apigateway:*")))
        .await;
    let second = emulator
        .assumed_role("deployer-two", Some(&allowing("apigateway:*")))
        .await;
    for (index, principal) in [&first, &second].into_iter().enumerate() {
        let stage_name = format!("session-{index}");
        plain_stage(&emulator, &principal.arn, &api_id, &stage_name).await;
        let reply = emulator
            .call(
                &principal.access_key_id,
                "PATCH",
                &format!("/v2/apis/{api_id}/stages/{stage_name}"),
                Some(json!({ "accessLogSettings": settings(Some("probe-group")) })),
            )
            .await;
        assert_eq!(
            reply.message(),
            denial(&principal.arn, NO_POLICY_ALLOWS),
            "case {:?}: expected the refusal to name this session, got {:?}",
            principal.arn,
            reply.message()
        );
        assert_ne!(
            first.arn, second.arn,
            "case \"two sessions\": expected two distinct session ARNs, got {:?}",
            first.arn
        );
    }

    // The account's own published credential holds no IAM policies — the position AWS account
    // root credentials are in — so nothing is withheld from it.
    plain_stage(&emulator, "the account's own credential", &api_id, "root").await;
    let served = emulator
        .call(
            ACCOUNT_KEY,
            "PATCH",
            &format!("/v2/apis/{api_id}/stages/root"),
            Some(json!({ "accessLogSettings": settings(Some("probe-group")) })),
        )
        .await;
    assert_eq!(
        served.status, 200,
        "case \"the account's own credential\": expected 200 from UpdateStage, got {} {:?} {}",
        served.status, served.error_code, served.body
    );
    let stored = get_stage(&emulator, &api_id, "root").await;
    assert_eq!(
        stored.body.get("accessLogSettings"),
        Some(&settings(Some("probe-group"))),
        "case \"the account's own credential\": expected GetStage to report the configured \
         settings, got {}",
        stored.body
    );
}
