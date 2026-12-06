// SPDX-License-Identifier: CC0-1.0

//! WHO an invoke of a route whose `AuthorizationType` is `AWS_IAM` is made as, as the event the
//! route's integration is handed reports it.
//!
//! The RULE these rows assert, one level above the recorded case (one signed GET):
//!
//! > `Route$AuthorizationType` gives `AWS_IAM` "for using AWS IAM permissions", and a request
//! > such a route ADMITTED was authenticated as a principal — the gateway verified its SigV4
//! > credential and then authorized that principal — so the event names the verified caller:
//! > the access key the request was signed with, the account that principal belongs to, the
//! > principal's own identifier and its ARN. Each payload format reports those facts in the
//! > member it defines for them — `requestContext.authorizer.iam` (`accessKey`, `accountId`,
//! > `callerId`, `userArn`, `userId`) in `2.0`, and `requestContext.identity` (`accessKey`,
//! > `accountId`, `caller`, `user`, `userArn`) in `1.0`. WHICH principal that is follows the
//! > credential: the assumed-role session a temporary credential was minted for, the IAM user
//! > that owns a long-term access key, and the account's own published credential for a key
//! > neither holds. A route whose type identifies no caller by credential (`NONE`) names none,
//! > however the request was signed.
//!
//! Every value asserted below is one the gateway RESOLVED out of the stores that hold those
//! identities — the token service's sessions and IAM's access keys, seeded through those
//! services' own state on the shared engine by
//! [`crate::websocket_connection_caller_identity`], whose WEBSOCKET suite presents the same
//! principals to the same reading — and read back from a Python handler that echoes the event
//! it was handed, so what is asserted is what a handler actually sees.
//!
//! The rows span what the rule generalises over: WHICH KIND of principal the presented
//! credential speaks for (a session, an IAM user's long-term key, a key this account holds no
//! record of), WHICH payload format version the route's integration states, and whether the
//! route authorizes by IAM at all.
//!
//! What this suite does NOT own is whether a presented signature VERIFIES — that is
//! `http_api_iam_payload_integrity.rs`, against an emulator whose request authentication is on
//! — nor which credential an `AWS_IAM` route requires at all (`http_api_signed_invoke.rs`).
//! This emulator verifies no signature, so every credential below is accepted as presented and
//! what is left to assert is WHO it names.

use serde_json::{json, Value};
use service_com_amazonaws_sts_awssecuritytokenservicev20110615::state as sts;
use smithy_server_runtime::MultiServiceRouter;

use crate::http_api_backend_dispatch::{
    control, emulator_with_lambda, given_function, lambda_integration, ECHO_EVENT,
};
use crate::websocket_connection_caller_identity::{
    given_session, given_user_key, presenting, session_arn, session_user_id, SESSION_KEY_ID,
    UNHELD_KEY_ID, USER_ID, USER_KEY_ID,
};
use crate::websocket_handshake_data_plane::{send, Answer};

/// The stage the api is deployed to: the one that serves the api's root.
const STAGE: &str = "$default";

/// The two payload format versions a Lambda proxy integration of an HTTP api states. Each is
/// reached through a route of its own, so one request's caller is read back in both formats.
const FORMATS: [&str; 2] = ["2.0", "1.0"];

/// The `AuthorizationType` a route states, and what the row expects of it.
const AWS_IAM: &str = "AWS_IAM";
const NONE: &str = "NONE";

/// The address `requestContext.identity.sourceIp` reports for a request this emulator's front
/// door read: the loopback address, which is where a client of it reaches it from. A `1.0`
/// event states it in the same object the verified caller is reported in, so a row that
/// asserts that object states it too.
const LOOPBACK_SOURCE_IP: &str = "127.0.0.1";

/// The path of the route serving `format` under `authorization_type`.
fn path_of(format: &str, authorization_type: &str) -> String {
    format!(
        "/{}-{}",
        authorization_type.to_ascii_lowercase(),
        format.replace('.', "-")
    )
}

/// One row: the credential the invoke presents, and the principal the event must then report.
struct Row {
    case: &'static str,
    access_key_id: &'static str,
    /// What the ARN member must carry for it.
    user_arn: fn() -> String,
    /// What the principal-identifier members must carry for it.
    principal_id: fn() -> String,
}

/// One api fronting [`ECHO_EVENT`] through one route per (payload format, authorization type),
/// deployed to a stage that serves the api's root. Answers the host its `ApiEndpoint` names.
async fn deploy(emulator: &MultiServiceRouter, function: &str, case: &str) -> String {
    let (status, api) = control(
        emulator,
        "POST",
        "/v2/apis",
        Some(json!({ "name": "iam-caller-identity-api", "protocolType": "HTTP" })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: CreateApi answered {status} {api}"
    );
    let api_id = api
        .get("apiId")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let host = api
        .get("apiEndpoint")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .split_once("://")
        .map(|(_scheme, rest)| rest.to_string())
        .unwrap_or_default();
    for format in FORMATS {
        let (status, integration) = control(
            emulator,
            "POST",
            &format!("/v2/apis/{api_id}/integrations"),
            Some(lambda_integration(function, format)),
        )
        .await;
        assert_eq!(
            status, 201,
            "case {case:?}: CreateIntegration({format}) answered {status} {integration}"
        );
        let integration_id = integration
            .get("integrationId")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        for authorization_type in [AWS_IAM, NONE] {
            let route_key = format!(
                "GET {}",
                path_of(format, authorization_type)
            );
            let (status, route) = control(
                emulator,
                "POST",
                &format!("/v2/apis/{api_id}/routes"),
                Some(json!({
                    "routeKey": route_key,
                    "authorizationType": authorization_type,
                    "target": format!("integrations/{integration_id}"),
                })),
            )
            .await;
            assert_eq!(
                status, 201,
                "case {case:?}: CreateRoute({route_key}) answered {status} {route}"
            );
        }
    }
    let (status, stage) = control(
        emulator,
        "POST",
        &format!("/v2/apis/{api_id}/stages"),
        Some(json!({ "stageName": STAGE, "autoDeploy": true })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: CreateStage answered {status} {stage}"
    );
    host
}

/// Send one invoke presenting `access_key_id` and answer the EVENT the function echoed.
async fn event_of(
    emulator: &MultiServiceRouter,
    host: &str,
    case: &str,
    path: &str,
    access_key_id: &str,
) -> Value {
    let credential = presenting(access_key_id);
    let answer: Answer = send(
        emulator,
        host,
        "GET",
        path,
        &[("authorization", credential.as_str())],
    )
    .await;
    assert_eq!(
        answer.status, 200,
        "case {case:?}: expected the function's 200 at {path}, got {}",
        answer.summary()
    );
    serde_json::from_slice::<Value>(&answer.bytes).unwrap_or_else(|error| {
        panic!(
            "case {case:?}: expected the echoed event, got {:?} ({error})",
            answer.text
        )
    })
}

/// The member of `event` the dotted `path` names, or `None` for one the event does not carry.
fn member(event: &Value, path: &str) -> Option<Value> {
    let mut found = event;
    for name in path.split('.') {
        found = found.get(name)?;
    }
    Some(found.clone())
}

/// RULE: an `AWS_IAM` route's event names the verified caller, in the member each payload
/// format defines for it.
#[tokio::test]
async fn an_aws_iam_routes_event_names_the_principal_the_credential_speaks_for() {
    let rows: &[Row] = &[
        Row {
            case: "an assumed-role session's temporary credential",
            access_key_id: SESSION_KEY_ID,
            user_arn: session_arn,
            principal_id: session_user_id,
        },
        Row {
            case: "an IAM user's long-term access key",
            access_key_id: USER_KEY_ID,
            user_arn: crate::websocket_connection_caller_identity::user_arn,
            principal_id: || USER_ID.to_string(),
        },
        Row {
            case: "an access key id neither store holds, which is the account's own credential",
            access_key_id: UNHELD_KEY_ID,
            user_arn: || sts::ambient_identity().arn,
            principal_id: || sts::ambient_identity().user_id,
        },
    ];

    let case = "an api whose AWS_IAM routes echo the event they were handed";
    let (emulator, engine) = emulator_with_lambda();
    given_user_key(&engine);
    given_session(&engine);
    let function = given_function(&emulator, &engine, case, "echoes-the-caller", ECHO_EVENT).await;
    let host = deploy(&emulator, &function, case).await;

    for row in rows {
        let principal = (row.principal_id)();
        let account = ::engine::emulator_account_id().to_string();
        for format in FORMATS {
            let case = format!("{} under payload format {format}", row.case);
            let path = path_of(format, AWS_IAM);
            let event = event_of(&emulator, &host, &case, &path, row.access_key_id).await;
            // The member each format reports the verified caller in, and the five facts it
            // states there.
            let (reported_at, expected) = if format == "2.0" {
                (
                    "requestContext.authorizer.iam",
                    json!({
                        "accessKey": row.access_key_id,
                        "accountId": account,
                        "callerId": principal,
                        "userArn": (row.user_arn)(),
                        "userId": principal,
                    }),
                )
            } else {
                (
                    "requestContext.identity",
                    json!({
                        "accessKey": row.access_key_id,
                        "accountId": account,
                        "caller": principal,
                        "user": principal,
                        "userArn": (row.user_arn)(),
                        // The two the gateway states about the request itself, which a `1.0`
                        // event reports in the same object.
                        "sourceIp": LOOPBACK_SOURCE_IP,
                        "userAgent": Value::Null,
                    }),
                )
            };
            let carried = member(&event, reported_at).unwrap_or(Value::Null);
            assert_eq!(
                carried, expected,
                "case {case:?}: expected the event's {reported_at} to name the principal the \
                 presented credential speaks for, {expected}, got {carried} in {event}"
            );
        }
    }
}

/// RULE's other half: a route whose `AuthorizationType` identifies no caller by credential
/// names none, however the request was signed — the gateway reports a caller it verified, not
/// a key id a client wrote into a field.
#[tokio::test]
async fn a_route_that_authorizes_no_caller_names_none_however_the_request_was_signed() {
    let case = "an api whose open routes echo the event they were handed";
    let (emulator, engine) = emulator_with_lambda();
    given_user_key(&engine);
    let function = given_function(&emulator, &engine, case, "echoes-the-open-call", ECHO_EVENT)
        .await;
    let host = deploy(&emulator, &function, case).await;

    for format in FORMATS {
        let case = format!("a NONE route reached with a credential under payload format {format}");
        let path = path_of(format, NONE);
        let event = event_of(&emulator, &host, &case, &path, USER_KEY_ID).await;
        // `2.0` reports no `authorizer` at all for such a route, and `1.0` reports the two
        // members the gateway states about the request itself and no principal.
        let authorizer = member(&event, "requestContext.authorizer");
        assert_eq!(
            authorizer, None,
            "case {case:?}: expected no requestContext.authorizer at all, got {authorizer:?} in \
             {event}"
        );
        for named in ["accessKey", "accountId", "caller", "user", "userArn"] {
            let carried = member(&event, &format!("requestContext.identity.{named}"));
            assert_eq!(
                carried, None,
                "case {case:?}: expected no requestContext.identity.{named}, got {carried:?} in \
                 {event}"
            );
        }
    }
}
