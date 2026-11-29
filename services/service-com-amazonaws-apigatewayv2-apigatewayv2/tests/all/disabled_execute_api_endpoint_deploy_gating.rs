// SPDX-License-Identifier: CC0-1.0

//! WHEN a change to `Api$DisableExecuteApiEndpoint` reaches a stage, which is not the same
//! question for the two protocols one control plane serves, and what the WEBSOCKET plane's
//! refusal of an opening handshake NAMES.
//!
//! `disabled_execute_api_endpoint.rs` spans the addressings and the stage shapes of the member
//! itself. This file is about the axis that table holds fixed — the DEPLOYMENT between the
//! control-plane change and the stage that serves a client:
//!
//! > The `DisableExecuteApiEndpoint` an HTTP api's `execute-api` endpoint is refused by is the
//! > api's OWN member, so setting it takes effect on every stage of the api at once, a stage
//! > still pinned to a deployment released before the change included, and clearing it puts
//! > every one of them back to serving — no redeployment either way. A WEBSOCKET api's
//! > endpoint is refused by the member its SERVING STAGE'S DEPLOYMENT froze instead, so such a
//! > stage keeps answering the opening handshake exactly as it did until a deployment released
//! > after the change is the one that stage serves: a stage whose `AutoDeploy` is on has one
//! > released to it by the service as soon as the api changes, and a stage pinned to a
//! > deployment of its caller's choosing keeps serving what that deployment froze until a new
//! > one is released to it (`CreateDeployment` naming the stage, or `UpdateStage` moving the
//! > stage onto a deployment created for it).
//!
//! And, for every handshake the GATEWAY refuses on that plane:
//!
//! > The refusal is a JSON body naming the call it refused — `message`, the `connectionId` of
//! > the connection the handshake would have opened, and the `requestId` of the request — and
//! > nothing else. The status and the `message` are the requirement of the class refused; the
//! > two ids are per-request values, fresh for every handshake.
//!
//! The rows span what the rules generalise over: the api's `ProtocolType`, how the stage was
//! released (pinned by its own `CreateDeployment`, and `AutoDeploy`), the stage name, which
//! direction the member moves in (set after the stage was deployed, and cleared after it was
//! deployed with the member set), how a later deployment reaches a pinned stage
//! (`CreateDeployment(StageName)` and `CreateDeployment` + `UpdateStage(DeploymentId)`), and
//! the gateway refusal classes the handshake can earn.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::api_lifecycle::{as_str, call, emulator, mock_integration, REGION};
use crate::websocket_connect_identity_source_socket_answer::{
    answered_at, Answered, SWITCHING_PROTOCOLS,
};
use crate::websocket_handshake_data_plane::{message, send, Answer};
use crate::websocket_transport_data_plane::dial_loopback;

/// The status and sentence a WEBSOCKET api's `execute-api` endpoint refuses a handshake it
/// serves no api or stage for — which is what a stage serving a deployment that froze the
/// default endpoint off is.
const FORBIDDEN: u16 = 403;
const FORBIDDEN_MESSAGE: &str = "Forbidden";

/// The status and sentence an HTTP api's `execute-api` endpoint answers a request it has
/// nothing for — which is what every stage of an api that turned its default endpoint off is.
const NOT_FOUND: u16 = 404;
const NOT_FOUND_MESSAGE: &str = "Not Found";

/// The status and sentence a gateway answers a connection request its api's own configuration
/// cannot be served from.
const INTERNAL_SERVER_ERROR: u16 = 500;
const INTERNAL_MESSAGE: &str = "Internal server error";

/// What an HTTP api's served route answers here: its `HTTP_PROXY` integration names "an
/// endpoint over the network" (`Integration$IntegrationUri`) this emulator opens no connection
/// to, so the caller is sent there with the redirect that preserves its method and body.
const TEMPORARY_REDIRECT: u16 = 307;

/// The upstream that integration names, so a served answer is told from any refusal by the
/// address it carries.
const UPSTREAM: &str = "https://upstream.example.com/orders";

/// The members a refusal the gateway states on the WEBSOCKET plane carries, and nothing else.
const REFUSAL_MEMBERS: [&str; 3] = ["connectionId", "message", "requestId"];

/// How many times a case looks at an answer it expects to be UNCHANGED by a control-plane
/// call: more than once, because what the rule claims is that the stage keeps answering the
/// same way rather than that it happened to once.
const SETTLED_READS: usize = 3;

/// One api of a row, with the address a client of it reaches it at.
struct Served {
    api_id: String,
    stage: String,
    /// For a WEBSOCKET api, the `host:port` of the socket its `ApiEndpoint` announces; for an
    /// HTTP api, the host of its own default `execute-api` endpoint.
    authority: String,
}

/// Create a WEBSOCKET api with a `$default` route over a `MOCK` integration, a stage, and
/// (unless the stage auto-deploys) a deployment released to it.
///
/// No `$connect` route: the connection request then has nothing to decide, so a handshake
/// every step lets through completes — which is what makes the ENDPOINT's own gate observable
/// on its own.
async fn websocket_api(
    emulator: &MultiServiceRouter,
    case: &str,
    stage: &str,
    auto_deploy: bool,
    disabled: bool,
) -> Served {
    let (status, created) = call(
        emulator,
        "POST",
        "/v2/apis",
        Some(json!({
            "name": "deploy-gated-endpoint",
            "protocolType": "WEBSOCKET",
            "routeSelectionExpression": "$request.body.action",
            "disableExecuteApiEndpoint": disabled
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: CreateApi must answer 201, got {created}"
    );
    let api_id = as_str(&created, "apiId");
    let announced = as_str(&created, "apiEndpoint");
    let authority = announced
        .strip_prefix("wss://")
        .unwrap_or_else(|| {
            panic!(
                "case {case:?}: a WEBSOCKET api must announce a wss:// socket, got \
                 {announced:?}"
            )
        })
        .to_string();
    let integration_id = mock_integration(emulator, case, &api_id).await;
    create_route(emulator, case, &api_id, "$default", &integration_id).await;
    create_stage(emulator, case, &api_id, stage, auto_deploy).await;
    if !auto_deploy {
        released(emulator, case, &api_id, stage).await;
    }
    Served {
        api_id,
        stage: stage.to_string(),
        authority,
    }
}

/// Create an HTTP api with one route over an `HTTP_PROXY` upstream, a stage, and (unless the
/// stage auto-deploys) a deployment released to it — the contrast half of the deployment rule.
async fn http_api(
    emulator: &MultiServiceRouter,
    case: &str,
    stage: &str,
    auto_deploy: bool,
    disabled: bool,
) -> Served {
    let (status, created) = call(
        emulator,
        "POST",
        "/v2/apis",
        Some(json!({
            "name": "deploy-gated-endpoint",
            "protocolType": "HTTP",
            "disableExecuteApiEndpoint": disabled
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: CreateApi must answer 201, got {created}"
    );
    let api_id = as_str(&created, "apiId");
    let (status, integration) = call(
        emulator,
        "POST",
        &format!("/v2/apis/{api_id}/integrations"),
        Some(json!({
            "integrationType": "HTTP_PROXY",
            "integrationUri": UPSTREAM,
            "integrationMethod": "ANY",
            "payloadFormatVersion": "1.0"
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: CreateIntegration must answer 201, got {integration}"
    );
    let integration_id = as_str(&integration, "integrationId");
    create_route(emulator, case, &api_id, "GET /orders", &integration_id).await;
    create_stage(emulator, case, &api_id, stage, auto_deploy).await;
    if !auto_deploy {
        released(emulator, case, &api_id, stage).await;
    }
    Served {
        stage: stage.to_string(),
        authority: format!("{api_id}.execute-api.{REGION}.amazonaws.com"),
        api_id,
    }
}

/// Create one route of the api over `integration_id`, open to every caller: what every row
/// here is about is the ENDPOINT's own gate, which is decided before the route's authorization
/// is reached at all, so no row declares one.
async fn create_route(
    emulator: &MultiServiceRouter,
    case: &str,
    api_id: &str,
    route_key: &str,
    integration_id: &str,
) {
    let body = json!({
        "routeKey": route_key,
        "target": format!("integrations/{integration_id}")
    });
    let (status, route) = call(
        emulator,
        "POST",
        &format!("/v2/apis/{api_id}/routes"),
        Some(body),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: CreateRoute must answer 201, got {route}"
    );
}

/// Create one stage of the api.
async fn create_stage(
    emulator: &MultiServiceRouter,
    case: &str,
    api_id: &str,
    stage: &str,
    auto_deploy: bool,
) {
    let (status, created) = call(
        emulator,
        "POST",
        &format!("/v2/apis/{api_id}/stages"),
        Some(json!({ "stageName": stage, "autoDeploy": auto_deploy })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: CreateStage must answer 201, got {created}"
    );
}

/// Release a deployment of the api's CURRENT configuration to `stage` with
/// `CreateDeployment(StageName)`, and answer the `DeploymentId` the stage now serves.
async fn released(
    emulator: &MultiServiceRouter,
    case: &str,
    api_id: &str,
    stage: &str,
) -> String {
    let (status, deployment) = call(
        emulator,
        "POST",
        &format!("/v2/apis/{api_id}/deployments"),
        Some(json!({ "stageName": stage })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: CreateDeployment must answer 201, got {deployment}"
    );
    serving(emulator, case, api_id, stage).await
}

/// The `DeploymentId` the stage reports serving, read back off `GetStage` so each step starts
/// from what the control plane says rather than from what a write answered.
async fn serving(
    emulator: &MultiServiceRouter,
    case: &str,
    api_id: &str,
    stage: &str,
) -> String {
    let (status, fetched) = call(
        emulator,
        "GET",
        &format!("/v2/apis/{api_id}/stages/{stage}"),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetStage must answer 200, got {fetched}"
    );
    let deployment_id = as_str(&fetched, "deploymentId");
    assert!(
        !deployment_id.is_empty(),
        "case {case:?}: the stage must carry a released deployment, got {fetched}"
    );
    deployment_id
}

/// How a deployment released AFTER the member changed becomes the one a pinned stage serves.
#[derive(Debug, Clone, Copy)]
enum Redeploy {
    /// `CreateDeployment` naming the stage, which releases it to that stage.
    ToTheStage,
    /// `CreateDeployment` with no stage, then `UpdateStage` moving the stage onto it — the
    /// two calls a deployment pipeline makes.
    ThenUpdateStage,
}

/// Put `stage` on a deployment of the api's current configuration, the way `how` says, and
/// require the stage to report serving a deployment it was not serving before.
async fn redeployed(
    emulator: &MultiServiceRouter,
    case: &str,
    served: &Served,
    how: Redeploy,
) {
    let before = serving(emulator, case, &served.api_id, &served.stage).await;
    let after = match how {
        Redeploy::ToTheStage => released(emulator, case, &served.api_id, &served.stage).await,
        Redeploy::ThenUpdateStage => {
            let (status, deployment) = call(
                emulator,
                "POST",
                &format!("/v2/apis/{}/deployments", served.api_id),
                Some(json!({})),
            )
            .await;
            assert_eq!(
                status, 201,
                "case {case:?}: CreateDeployment must answer 201, got {deployment}"
            );
            let deployment_id = as_str(&deployment, "deploymentId");
            let (status, updated) = call(
                emulator,
                "PATCH",
                &format!("/v2/apis/{}/stages/{}", served.api_id, served.stage),
                Some(json!({ "deploymentId": deployment_id })),
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: UpdateStage must answer 200, got {updated}"
            );
            serving(emulator, case, &served.api_id, &served.stage).await
        }
    };
    assert_ne!(
        after, before,
        "case {case:?}: the stage must serve the deployment released to it, not the one it \
         served before"
    );
}

/// Set `DisableExecuteApiEndpoint` on the api and read it back off `GetApi`, so what follows is
/// driven by the value the control plane reports rather than by the patch.
async fn set_disabled(emulator: &MultiServiceRouter, case: &str, api_id: &str, disabled: bool) {
    let (status, updated) = call(
        emulator,
        "PATCH",
        &format!("/v2/apis/{api_id}"),
        Some(json!({ "disableExecuteApiEndpoint": disabled })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: UpdateApi must answer 201, got {updated}"
    );
    let (status, fetched) = call(emulator, "GET", &format!("/v2/apis/{api_id}"), None).await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetApi must answer 200, got {fetched}"
    );
    assert_eq!(
        fetched
            .get("disableExecuteApiEndpoint")
            .and_then(Value::as_bool),
        Some(disabled),
        "case {case:?}: GetApi must report the member the api was patched with, got {fetched}"
    );
}

/// Write one opening handshake to the api's announced socket and read what it was answered
/// with, over the one raw-wire reader this crate has
/// (`websocket_connect_identity_source_socket_answer`).
async fn handshake(case: &str, served: &Served, path: &str) -> Answered {
    let stream = dial_loopback(case, &served.authority)
        .await
        .unwrap_or_else(|error| {
            panic!(
                "case {case:?}: the announced socket {:?} must accept a connection, got {error}",
                served.authority
            )
        });
    answered_at(case, stream, &served.authority, path, &[]).await
}

/// Assert the WEBSOCKET stage COMPLETED the handshake: `101`, and the field RFC 6455 §4.2.2
/// requires of a completed one.
fn assert_upgraded(case: &str, answered: &Answered) {
    assert_eq!(
        answered.status, SWITCHING_PROTOCOLS,
        "case {case:?}: expected the handshake completed {SWITCHING_PROTOCOLS}, got {} with \
         head {:?} and body {:?}",
        answered.status, answered.head, answered.body
    );
    assert!(
        answered
            .head
            .to_ascii_lowercase()
            .contains("sec-websocket-accept"),
        "case {case:?}: a completed handshake carries the accept field, got {:?}",
        answered.head
    );
}

/// Assert the WEBSOCKET stage REFUSED the handshake with `status` and `message`, in the
/// envelope that names the call: the three members [`REFUSAL_MEMBERS`] and nothing else.
fn assert_refused(case: &str, answered: &Answered, status: u16, message: &str) {
    assert_eq!(
        answered.status, status,
        "case {case:?}: expected the handshake refused {status}, got {} with head {:?} and \
         body {:?}",
        answered.status, answered.head, answered.body
    );
    assert!(
        !answered
            .head
            .to_ascii_lowercase()
            .contains("sec-websocket-accept"),
        "case {case:?}: a refused handshake carries no accept field, got {:?}",
        answered.head
    );
    let body: Value = serde_json::from_str(&answered.body).unwrap_or_else(|error| {
        panic!(
            "case {case:?}: expected a JSON refusal body, got {:?} ({error})",
            answered.body
        )
    });
    let object = body.as_object().unwrap_or_else(|| {
        panic!(
            "case {case:?}: expected a JSON object naming the refused call, got {:?}",
            answered.body
        )
    });
    let mut members: Vec<&str> = object.keys().map(String::as_str).collect();
    members.sort_unstable();
    assert_eq!(
        members,
        REFUSAL_MEMBERS.to_vec(),
        "case {case:?}: expected exactly the members {REFUSAL_MEMBERS:?}, got {:?}",
        answered.body
    );
    assert_eq!(
        object.get("message").and_then(Value::as_str),
        Some(message),
        "case {case:?}: expected the refusal worded {message:?}, got {:?}",
        answered.body
    );
    for named in ["connectionId", "requestId"] {
        let value = object.get(named).and_then(Value::as_str).unwrap_or_default();
        assert!(
            !value.trim().is_empty(),
            "case {case:?}: the refusal must name the call's {named}, got {:?}",
            answered.body
        );
    }
}

/// One row of the pinned-stage table: the stage, the value the api was CREATED with, and how
/// the row puts the stage on a later deployment.
struct PinnedRow {
    case: &'static str,
    stage: &'static str,
    /// The member's value at CREATE time, which is the value the stage's first deployment
    /// froze; the row then drives it to the other value and back.
    disabled_at_create: bool,
    redeploy: Redeploy,
}

const PINNED_ROWS: &[PinnedRow] = &[
    PinnedRow {
        case: "a stage deployed while the endpoint served, the member set afterwards",
        stage: "live",
        disabled_at_create: false,
        redeploy: Redeploy::ToTheStage,
    },
    PinnedRow {
        case: "a stage deployed with the endpoint already off, the member cleared afterwards",
        stage: "prod",
        disabled_at_create: true,
        redeploy: Redeploy::ToTheStage,
    },
    PinnedRow {
        case: "a stage at a name of an unusual form, moved onto a deployment by UpdateStage",
        stage: "Stage_1-x",
        disabled_at_create: false,
        redeploy: Redeploy::ThenUpdateStage,
    },
    PinnedRow {
        case: "a stage deployed with the endpoint off, moved onto a deployment by UpdateStage",
        stage: "blue-green",
        disabled_at_create: true,
        redeploy: Redeploy::ThenUpdateStage,
    },
];

#[tokio::test]
async fn a_websocket_stage_keeps_the_endpoint_its_deployment_froze_until_it_is_redeployed() {
    for row in PINNED_ROWS {
        let emulator = emulator();
        let case = row.case;
        let served = websocket_api(&emulator, case, row.stage, false, row.disabled_at_create).await;
        let path = format!("/{}", served.stage);

        // What the stage's own deployment froze is what it answers.
        let answered = handshake(case, &served, &path).await;
        if row.disabled_at_create {
            assert_refused(case, &answered, FORBIDDEN, FORBIDDEN_MESSAGE);
        } else {
            assert_upgraded(case, &answered);
        }

        // The member moves, and the stage does not: it keeps answering what its deployment
        // froze, read more than once so the claim is about a settled answer.
        set_disabled(&emulator, case, &served.api_id, !row.disabled_at_create).await;
        for read in 0..SETTLED_READS {
            let case = format!("{case} [read {read} after the member changed]");
            let answered = handshake(&case, &served, &path).await;
            if row.disabled_at_create {
                assert_refused(&case, &answered, FORBIDDEN, FORBIDDEN_MESSAGE);
            } else {
                assert_upgraded(&case, &answered);
            }
        }

        // And a deployment released AFTER the change is what moves the stage onto it.
        redeployed(&emulator, case, &served, row.redeploy).await;
        let case_after = format!("{case} [redeployed]");
        let answered = handshake(&case_after, &served, &path).await;
        if row.disabled_at_create {
            assert_upgraded(&case_after, &answered);
        } else {
            assert_refused(&case_after, &answered, FORBIDDEN, FORBIDDEN_MESSAGE);
        }

        // The other direction of the same rule, from the state the redeploy left.
        set_disabled(&emulator, case, &served.api_id, row.disabled_at_create).await;
        let case_back = format!("{case} [the member moved back, not yet redeployed]");
        let answered = handshake(&case_back, &served, &path).await;
        if row.disabled_at_create {
            assert_upgraded(&case_back, &answered);
        } else {
            assert_refused(&case_back, &answered, FORBIDDEN, FORBIDDEN_MESSAGE);
        }
        redeployed(&emulator, case, &served, row.redeploy).await;
        let case_back = format!("{case} [the member moved back and redeployed]");
        let answered = handshake(&case_back, &served, &path).await;
        if row.disabled_at_create {
            assert_refused(&case_back, &answered, FORBIDDEN, FORBIDDEN_MESSAGE);
        } else {
            assert_upgraded(&case_back, &answered);
        }
    }
}

#[tokio::test]
async fn a_websocket_stage_that_auto_deploys_follows_the_member_with_no_caller_deployment() {
    // `AutoDeploy` is "whether updates to an API automatically trigger a new deployment"
    // (`Stage$AutoDeploy`), so the service releases the deployment that carries the change and
    // no caller deploys anything.
    for (case, stage, disabled_at_create) in [
        (
            "an AutoDeploy stage whose api turned the endpoint off after it was created",
            "live",
            false,
        ),
        (
            "an AutoDeploy stage at an unusual name whose api was created with it off",
            "Stage_1-x",
            true,
        ),
    ] {
        let emulator = emulator();
        let served = websocket_api(&emulator, case, stage, true, disabled_at_create).await;
        let path = format!("/{}", served.stage);

        for (step, disabled) in [
            disabled_at_create,
            !disabled_at_create,
            disabled_at_create,
        ]
        .into_iter()
        .enumerate()
        {
            let case = format!("{case} [step {step}, DisableExecuteApiEndpoint {disabled}]");
            if step > 0 {
                set_disabled(&emulator, &case, &served.api_id, disabled).await;
            }
            let answered = handshake(&case, &served, &path).await;
            if disabled {
                assert_refused(&case, &answered, FORBIDDEN, FORBIDDEN_MESSAGE);
            } else {
                assert_upgraded(&case, &answered);
            }
        }
    }
}

#[tokio::test]
async fn an_http_stage_follows_the_api_member_with_no_redeployment() {
    // The contrast half of the rule: an HTTP api's endpoint reads the api's own member, so a
    // stage pinned to a deployment released BEFORE the change is refused too, and clearing it
    // puts the same stage back to serving with nothing redeployed.
    for (case, stage, auto_deploy, disabled_at_create) in [
        (
            "a stage pinned by its own deployment and never redeployed",
            "prod",
            false,
            false,
        ),
        (
            "an AutoDeploy stage whose api was created with the endpoint off",
            "live",
            true,
            true,
        ),
    ] {
        let emulator = emulator();
        let served = http_api(&emulator, case, stage, auto_deploy, disabled_at_create).await;
        let path = format!("/{}/orders", served.stage);

        for (step, disabled) in [
            disabled_at_create,
            !disabled_at_create,
            disabled_at_create,
        ]
        .into_iter()
        .enumerate()
        {
            let case = format!("{case} [step {step}, DisableExecuteApiEndpoint {disabled}]");
            if step > 0 {
                set_disabled(&emulator, &case, &served.api_id, disabled).await;
            }
            let answer: Answer = send(&emulator, &served.authority, "GET", &path, &[]).await;
            if disabled {
                assert_eq!(
                    answer.status, NOT_FOUND,
                    "case {case:?}: expected {NOT_FOUND} with no redeployment, got {}",
                    answer.summary()
                );
                assert_eq!(
                    message(&answer),
                    NOT_FOUND_MESSAGE,
                    "case {case:?}: expected the {NOT_FOUND_MESSAGE:?} body, got {}",
                    answer.summary()
                );
            } else {
                assert_eq!(
                    answer.status, TEMPORARY_REDIRECT,
                    "case {case:?}: expected the route's own answer with no redeployment, got {}",
                    answer.summary()
                );
                assert_eq!(
                    answer.location.as_deref(),
                    Some(UPSTREAM),
                    "case {case:?}: expected the upstream {UPSTREAM:?} in Location, got {:?}",
                    answer.location
                );
            }
        }
    }
}

/// What a row of the refusal table stands up, which is what decides the class refused.
#[derive(Debug, Clone, Copy)]
enum Refused {
    /// A deployed stage whose deployment froze the default endpoint off.
    DisabledEndpoint,
    /// A stage the api holds, with no deployment released to it.
    Undeployed,
    /// A path naming no stage of the api at all.
    UnknownStage,
    /// A `$connect` route bound to a `MOCK` integration, which invokes no backend that could
    /// decide the connection: a configuration the gateway cannot serve the connection request
    /// from.
    MockConnect,
}

#[tokio::test]
async fn a_refused_handshake_names_the_connection_and_the_request_it_refused() {
    let rows: &[(&str, Refused, u16, &str)] = &[
        (
            "a stage whose deployment froze the default endpoint off",
            Refused::DisabledEndpoint,
            FORBIDDEN,
            FORBIDDEN_MESSAGE,
        ),
        (
            "a stage with no deployment released to it",
            Refused::Undeployed,
            FORBIDDEN,
            FORBIDDEN_MESSAGE,
        ),
        (
            "a path naming no stage of the api",
            Refused::UnknownStage,
            FORBIDDEN,
            FORBIDDEN_MESSAGE,
        ),
        (
            "a $connect route no backend can decide the connection with",
            Refused::MockConnect,
            INTERNAL_SERVER_ERROR,
            INTERNAL_MESSAGE,
        ),
    ];

    for (case, shape, status, message) in rows {
        let emulator = emulator();
        let (served, path) = match shape {
            Refused::DisabledEndpoint => {
                let served = websocket_api(&emulator, case, "live", false, true).await;
                let path = format!("/{}", served.stage);
                (served, path)
            }
            Refused::Undeployed => {
                let served = websocket_api(&emulator, case, "live", false, false).await;
                // A second stage of the same api, left with no deployment of its own.
                create_stage(&emulator, case, &served.api_id, "fresh", false).await;
                (served, "/fresh".to_string())
            }
            Refused::UnknownStage => {
                let served = websocket_api(&emulator, case, "live", false, false).await;
                (served, "/no-such-stage".to_string())
            }
            Refused::MockConnect => {
                let served = websocket_api(&emulator, case, "live", false, false).await;
                let integration_id = mock_integration(&emulator, case, &served.api_id).await;
                create_route(
                    &emulator,
                    case,
                    &served.api_id,
                    "$connect",
                    &integration_id,
                )
                .await;
                released(&emulator, case, &served.api_id, &served.stage).await;
                let path = format!("/{}", served.stage);
                (served, path)
            }
        };

        // Two handshakes of the same case: each is refused the same way, and each names ITS
        // OWN call — the two ids are per-request values, so no refusal repeats another's.
        let first = handshake(case, &served, &path).await;
        assert_refused(case, &first, *status, message);
        let second = handshake(case, &served, &path).await;
        assert_refused(case, &second, *status, message);
        for named in ["connectionId", "requestId"] {
            assert_ne!(
                named_member(&first, named),
                named_member(&second, named),
                "case {case:?}: each refusal names its own call, so two of them carry two \
                 {named} values, got {:?} and {:?}",
                first.body,
                second.body
            );
        }
    }
}

/// One member of a refusal body, for an assertion that compares two refusals.
fn named_member(answered: &Answered, member: &str) -> String {
    serde_json::from_str::<Value>(&answered.body)
        .ok()
        .as_ref()
        .and_then(|document| document.get(member))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}
