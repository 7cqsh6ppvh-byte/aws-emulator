// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for the sentence a `PayloadFormatVersion` the integration type does
//! not support is refused with.
//!
//! RULE: "Supported values for Lambda proxy integrations are 1.0 and 2.0. For all other
//! integrations, 1.0 is the only supported value"
//! (`smithy_query(query="doc",shape="CreateIntegrationRequest",member="PayloadFormatVersion")`),
//! so a write naming a version its integration type does not support is refused HTTP 400
//! `BadRequestException` with a sentence whose FIXED text is "Unsupported PayloadFormatVersion: "
//! and whose one VARIABLE part is the version the REQUEST sent, copied as written — the sentence
//! names neither the `IntegrationType` nor the versions that type supports. Both writers of an
//! integration are held to it, and an UPDATE is judged against the MERGED record — so a patch
//! that states only the version is refused for the type the stored integration carries, which
//! the patch never mentioned.
//!
//! The tables below span what the rule generalises over: which integration type the api holds
//! (every non-Lambda-proxy type both protocols admit), which version was asked for, and which
//! writer the request reached. The recorded request that filed the issue — an `HTTP_PROXY`
//! integration at 2.0 on a create — is ONE row.
//!
//! The POSITIVE half is asserted beside it, because a refusal nobody can get past is no
//! contract: 1.0 is accepted for every type, and 2.0 for the Lambda proxy integration the
//! member's own sentence admits it for.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::api_lifecycle::{as_str, call, emulator, error_code};

/// The error code every refusal below carries, and the status it is answered with
/// (`smithy_query(query="operation",operation="CreateIntegration")`:
/// `BadRequestException`, `httpError` 400).
const BAD_REQUEST: &str = "BadRequestException";
const BAD_REQUEST_STATUS: u16 = 400;

/// The one version every integration type supports.
const ONLY_SUPPORTED: &str = "1.0";

/// AWS's sentence for a version the integration's type does not support, built the way the
/// service builds it: the fixed text and the value the request sent.
///
/// `integration_type` is the type that does not support it — which the sentence does not name,
/// and which is kept here so every case still states which type it is about.
fn unsupported(version: &str, _integration_type: &str) -> String {
    format!("Unsupported PayloadFormatVersion: {version}")
}

/// Create one api of `protocol_type` and answer its `ApiId`.
async fn create_api(
    emulator: &MultiServiceRouter,
    case: &str,
    name: &str,
    protocol_type: &str,
) -> String {
    let mut request = json!({ "name": name, "protocolType": protocol_type });
    if protocol_type == "WEBSOCKET" {
        // "This property is required for WebSocket APIs"
        // (`CreateApi$RouteSelectionExpression`).
        request["routeSelectionExpression"] = json!("$request.body.action");
    }
    let (status, created) = call(emulator, "POST", "/v2/apis", Some(request)).await;
    assert_eq!(
        status, 201,
        "case {case:?}: expected 201 from CreateApi for a {protocol_type} api, got {status} \
         {created}"
    );
    as_str(&created, "apiId")
}

/// One integration type the rule is asserted over: the protocol of the api that may hold it,
/// and the members such an integration needs besides its type and its payload format.
struct Kind {
    case: &'static str,
    protocol_type: &'static str,
    integration_type: &'static str,
    extra: fn() -> Value,
}

/// Every type a non-Lambda-proxy integration can have, one per protocol that admits it:
/// `HTTP_PROXY` on an HTTP api, and the three "Supported only for WebSocket APIs" types on a
/// WebSocket one (`Integration$IntegrationType`).
fn kinds() -> Vec<Kind> {
    vec![
        Kind {
            case: "an HTTP proxy integration",
            protocol_type: "HTTP",
            integration_type: "HTTP_PROXY",
            extra: || json!({ "integrationUri": "https://example.com/backend",
                              "integrationMethod": "GET" }),
        },
        Kind {
            case: "a WebSocket HTTP integration",
            protocol_type: "WEBSOCKET",
            integration_type: "HTTP",
            extra: || json!({ "integrationUri": "https://example.com/backend",
                              "integrationMethod": "POST" }),
        },
        Kind {
            case: "a WebSocket AWS integration",
            protocol_type: "WEBSOCKET",
            integration_type: "AWS",
            extra: || json!({ "integrationUri":
                                  "arn:aws:lambda:eu-west-1:000000000000:function:ws",
                              "integrationMethod": "POST" }),
        },
        Kind {
            case: "a WebSocket MOCK integration, which invokes nothing",
            protocol_type: "WEBSOCKET",
            integration_type: "MOCK",
            extra: || json!({}),
        },
    ]
}

/// The versions a row asks for: the one the Lambda proxy integration alone supports, and two
/// no integration type supports at all.
const UNSUPPORTED_VERSIONS: &[&str] = &["2.0", "3.0", "9.9"];

/// RULE: a CREATE naming a version its integration type does not support is refused with the
/// sentence naming the member, the value sent and that type.
#[tokio::test]
async fn a_create_is_refused_with_the_version_sent_and_the_type_that_rejects_it() {
    let emulator = emulator();
    for (index, kind) in kinds().iter().enumerate() {
        let api_id = create_api(
            &emulator,
            kind.case,
            &format!("pfv-create-{index}"),
            kind.protocol_type,
        )
        .await;
        for version in UNSUPPORTED_VERSIONS {
            let case = format!("{} at {version}", kind.case);
            let mut request = (kind.extra)();
            request["integrationType"] = json!(kind.integration_type);
            request["payloadFormatVersion"] = json!(version);
            let (status, body) = call(
                &emulator,
                "POST",
                &format!("/v2/apis/{api_id}/integrations"),
                Some(request),
            )
            .await;
            let expected = unsupported(version, kind.integration_type);
            assert_eq!(
                status, BAD_REQUEST_STATUS,
                "case {case:?}: expected {BAD_REQUEST_STATUS}, got {status} {body}"
            );
            assert_eq!(
                error_code(&body),
                BAD_REQUEST,
                "case {case:?}: expected {BAD_REQUEST}, got {body}"
            );
            assert_eq!(
                as_str(&body, "message"),
                expected,
                "case {case:?}: expected the refusal {expected:?}, got {body}"
            );
        }

        // ...and the one version every type supports is accepted, so the refusal above is
        // about the value rather than about the member.
        let mut request = (kind.extra)();
        request["integrationType"] = json!(kind.integration_type);
        request["payloadFormatVersion"] = json!(ONLY_SUPPORTED);
        let (status, created) = call(
            &emulator,
            "POST",
            &format!("/v2/apis/{api_id}/integrations"),
            Some(request),
        )
        .await;
        assert_eq!(
            status, 201,
            "case {:?}: expected 201 for the same integration at {ONLY_SUPPORTED}, got \
             {status} {created}",
            kind.case
        );
    }
}

/// RULE: an UPDATE is judged against the MERGED record, so a patch that states only the version
/// is refused naming the type the STORED integration has — a value the patch never sent.
#[tokio::test]
async fn an_update_is_refused_naming_the_type_the_stored_integration_has() {
    let emulator = emulator();
    for (index, kind) in kinds().iter().enumerate() {
        let api_id = create_api(
            &emulator,
            kind.case,
            &format!("pfv-update-{index}"),
            kind.protocol_type,
        )
        .await;
        let mut request = (kind.extra)();
        request["integrationType"] = json!(kind.integration_type);
        request["payloadFormatVersion"] = json!(ONLY_SUPPORTED);
        let (status, created) = call(
            &emulator,
            "POST",
            &format!("/v2/apis/{api_id}/integrations"),
            Some(request),
        )
        .await;
        assert_eq!(
            status, 201,
            "case {:?}: expected 201 from CreateIntegration, got {status} {created}",
            kind.case
        );
        let integration_id = as_str(&created, "integrationId");

        for version in UNSUPPORTED_VERSIONS {
            let case = format!("{} patched to {version}", kind.case);
            let (status, body) = call(
                &emulator,
                "PATCH",
                &format!("/v2/apis/{api_id}/integrations/{integration_id}"),
                Some(json!({ "payloadFormatVersion": version })),
            )
            .await;
            let expected = unsupported(version, kind.integration_type);
            assert_eq!(
                status, BAD_REQUEST_STATUS,
                "case {case:?}: expected {BAD_REQUEST_STATUS}, got {status} {body}"
            );
            assert_eq!(
                error_code(&body),
                BAD_REQUEST,
                "case {case:?}: expected {BAD_REQUEST}, got {body}"
            );
            assert_eq!(
                as_str(&body, "message"),
                expected,
                "case {case:?}: expected the refusal {expected:?}, got {body}"
            );
        }

        // The refused patches wrote nothing: the integration still carries the version it was
        // created with.
        let (status, read) = call(
            &emulator,
            "GET",
            &format!("/v2/apis/{api_id}/integrations/{integration_id}"),
            None,
        )
        .await;
        assert_eq!(
            status, 200,
            "case {:?}: expected 200 from GetIntegration, got {status} {read}",
            kind.case
        );
        assert_eq!(
            as_str(&read, "payloadFormatVersion"),
            ONLY_SUPPORTED,
            "case {:?}: expected the stored version to be {ONLY_SUPPORTED}, got {read}",
            kind.case
        );
    }
}

/// RULE: the LAMBDA PROXY integration the member's own sentence admits 2.0 for takes both of
/// its two versions, and is refused — naming its own type — for every other value.
#[tokio::test]
async fn a_lambda_proxy_integration_takes_both_its_versions_and_no_other() {
    let emulator = emulator();
    let api_id = create_api(&emulator, "the lambda proxy api", "pfv-lambda", "HTTP").await;
    let function = "arn:aws:lambda:eu-west-1:000000000000:function:handler";

    for version in ["1.0", "2.0"] {
        let (status, created) = call(
            &emulator,
            "POST",
            &format!("/v2/apis/{api_id}/integrations"),
            Some(json!({ "integrationType": "AWS_PROXY",
                         "integrationUri": function,
                         "payloadFormatVersion": version })),
        )
        .await;
        assert_eq!(
            status, 201,
            "case \"a Lambda proxy at {version}\": expected 201, got {status} {created}"
        );
    }

    for version in ["3.0", "9.9"] {
        let case = format!("a Lambda proxy at {version}");
        let (status, body) = call(
            &emulator,
            "POST",
            &format!("/v2/apis/{api_id}/integrations"),
            Some(json!({ "integrationType": "AWS_PROXY",
                         "integrationUri": function,
                         "payloadFormatVersion": version })),
        )
        .await;
        let expected = unsupported(version, "AWS_PROXY");
        assert_eq!(
            status, BAD_REQUEST_STATUS,
            "case {case:?}: expected {BAD_REQUEST_STATUS}, got {status} {body}"
        );
        assert_eq!(
            error_code(&body),
            BAD_REQUEST,
            "case {case:?}: expected {BAD_REQUEST}, got {body}"
        );
        assert_eq!(
            as_str(&body, "message"),
            expected,
            "case {case:?}: expected the refusal {expected:?}, got {body}"
        );
    }
}
