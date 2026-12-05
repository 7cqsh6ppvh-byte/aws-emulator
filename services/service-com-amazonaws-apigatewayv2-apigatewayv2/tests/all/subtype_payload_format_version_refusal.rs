// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for the refusal of an integration that names an AWS service action
//! and asks for a payload format version that action has no behaviour for.
//!
//! RULE: "Supported values for Lambda proxy integrations are 1.0 and 2.0. For all other
//! integrations, 1.0 is the only supported value"
//! (`smithy_query(query="doc",shape="CreateIntegrationRequest",member="PayloadFormatVersion")`),
//! and an `AWS_PROXY` integration naming an `IntegrationSubtype` "Specifies the AWS service
//! action to invoke" (`CreateIntegrationRequest$IntegrationSubtype`) rather than a function —
//! so it is one of those "all other integrations". Such a write is therefore refused with
//! HTTP 400 and `BadRequestException`, and the sentence is about the OPERATION the request
//! named, not about the version value: `Operation: <IntegrationSubtype> is not supported.`
//! An integration naming NO subtype has no operation to name, and its refusal names the
//! member, the value and the integration type instead.
//!
//! The tables below span the class the rule generalises over — which subtype the integration
//! names (every one this service catalogues, and values it catalogues none of), which version
//! was asked for, and which writer the request reached: the create, the update, and an import,
//! where the same gate's sentence is the reason that path's integration was skipped with. The
//! recorded request that filed the issue — `EventBridge-PutEvents` at 2.0 on a create — is ONE
//! row.

use serde_json::{json, Map, Value};
use service_com_amazonaws_apigatewayv2_apigatewayv2::state::integration_subtype::{
    first_class_subtype, unsupported_subtype_operation_message, FIRST_CLASS_SUBTYPES,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::api_import::{import, stored_integrations};
use crate::api_lifecycle::{as_str, call, emulator, error_code};

/// The one `PayloadFormatVersion` every integration supports, and so the only one a subtype
/// integration may be written with.
const ONLY_SUPPORTED_VERSION: &str = "1.0";

/// Create one HTTP api and answer its `ApiId`.
async fn http_api(emulator: &MultiServiceRouter, case: &str, name: &str) -> String {
    let (status, created) = call(
        emulator,
        "POST",
        "/v2/apis",
        Some(json!({ "name": name, "protocolType": "HTTP" })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: expected 201 from CreateApi, got {status} {created}"
    );
    as_str(&created, "apiId")
}

/// The `RequestParameters` an integration of `subtype` has to be written with: the arguments
/// its action requires, read off the catalog that states them rather than written out per row
/// (a subtype the catalog does not hold requires none).
fn required_parameters(subtype: &str) -> Value {
    let entries: Map<String, Value> = first_class_subtype(subtype)
        .map(|known| known.required_parameters)
        .unwrap_or_default()
        .iter()
        .map(|parameter| ((*parameter).to_string(), json!("$request.body.value")))
        .collect();
    Value::Object(entries)
}

/// The `CreateIntegration` body for an `AWS_PROXY` integration naming `subtype` at `version`.
fn subtype_integration(subtype: &str, version: &str) -> Value {
    json!({
        "integrationType": "AWS_PROXY",
        "integrationSubtype": subtype,
        "payloadFormatVersion": version,
        "requestParameters": required_parameters(subtype)
    })
}

/// Assert one refusal end to end: the status, the error code and the message.
fn assert_refusal(case: &str, code: &str, message: &str, answer: &(u16, Value)) {
    let (status, body) = answer;
    assert_eq!(
        *status, 400,
        "case {case:?}: expected 400, got {status} {body}"
    );
    assert_eq!(
        error_code(body),
        code,
        "case {case:?}: expected {code}, got {body}"
    );
    assert_eq!(
        as_str(body, "message"),
        message,
        "case {case:?}: expected the refusal {message:?}, got {body}"
    );
}

/// Every subtype this service catalogues is refused at a version its operation does not
/// support, with the sentence that names that operation — on the create AND on the update,
/// and the version the integration already carries survives the refused update.
#[tokio::test]
async fn every_subtype_integration_is_refused_at_an_unsupported_version_naming_its_operation() {
    let emulator = emulator();
    for (index, known) in FIRST_CLASS_SUBTYPES.iter().enumerate() {
        let subtype = known.name;
        let case = subtype;
        let api_id = http_api(&emulator, case, &format!("subtype-payload-{index}")).await;
        let expected = unsupported_subtype_operation_message(subtype);
        let integrations = format!("/v2/apis/{api_id}/integrations");

        // The create leg: refused, and the sentence names the operation rather than the
        // version member.
        let answer = call(
            &emulator,
            "POST",
            &integrations,
            Some(subtype_integration(subtype, "2.0")),
        )
        .await;
        assert_refusal(case, "BadRequestException", &expected, &answer);
        assert!(
            !answer.1.to_string().contains("PayloadFormatVersion"),
            "case {case:?}: the refusal is about the operation, so it must not name the \
             version member, got {}",
            answer.1
        );

        // The same integration at the one supported version is accepted...
        let (status, created) = call(
            &emulator,
            "POST",
            &integrations,
            Some(subtype_integration(subtype, ONLY_SUPPORTED_VERSION)),
        )
        .await;
        assert_eq!(
            status, 201,
            "case {case:?}: expected 201 for the same integration at \
             {ONLY_SUPPORTED_VERSION}, got {status} {created}"
        );
        let integration_id = as_str(&created, "integrationId");
        let uri = format!("{integrations}/{integration_id}");

        // ... and the update leg answers the create's sentence for the same pair.
        let answer = call(
            &emulator,
            "PATCH",
            &uri,
            Some(json!({ "payloadFormatVersion": "2.0" })),
        )
        .await;
        assert_refusal(case, "BadRequestException", &expected, &answer);

        let (status, fetched) = call(&emulator, "GET", &uri, None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from GetIntegration, got {status} {fetched}"
        );
        assert_eq!(
            as_str(&fetched, "payloadFormatVersion"),
            ONLY_SUPPORTED_VERSION,
            "case {case:?}: the refused patch must leave the stored version as it was, \
             got {fetched}"
        );
    }
}

/// Whatever version a subtype integration asks for, the refusal is the SAME sentence: the
/// rows span the FORM of the value — the Lambda proxy's second version, a higher one, a
/// bare number, a three-part version — and only the one supported value is written.
#[tokio::test]
async fn the_version_asked_for_never_changes_the_sentence_a_subtype_is_refused_with() {
    let emulator = emulator();
    // A subtype the filed issue did not cite, so the rule is asserted away from the
    // recorded row as well.
    let subtype = "SQS-ReceiveMessage";
    let expected = unsupported_subtype_operation_message(subtype);
    let api_id = http_api(&emulator, subtype, "subtype-payload-versions").await;
    let integrations = format!("/v2/apis/{api_id}/integrations");

    for version in ["2.0", "3.0", "2", "1.0.0", "0.9", "10.0"] {
        let case = format!("{subtype} at {version}");
        let answer = call(
            &emulator,
            "POST",
            &integrations,
            Some(subtype_integration(subtype, version)),
        )
        .await;
        assert_refusal(&case, "BadRequestException", &expected, &answer);
    }

    let (status, created) = call(
        &emulator,
        "POST",
        &integrations,
        Some(subtype_integration(subtype, ONLY_SUPPORTED_VERSION)),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {subtype:?}: expected 201 at {ONLY_SUPPORTED_VERSION}, got {status} {created}"
    );
}

/// The operation named in the sentence is the one the REQUEST named, catalogued or not; an
/// integration that names no operation at all is refused with the sentence naming the member,
/// the value and the integration type instead.
#[tokio::test]
async fn the_sentence_names_the_operation_the_request_asked_for_and_nothing_else() {
    /// One row: the integration written, and the sentence it is refused with.
    struct Row {
        case: &'static str,
        request: Value,
        expected: String,
    }
    let rows = [
        Row {
            case: "the subtype the issue cited",
            request: subtype_integration("EventBridge-PutEvents", "2.0"),
            expected: unsupported_subtype_operation_message("EventBridge-PutEvents"),
        },
        Row {
            case: "an action of a service this emulator catalogues no subtype of",
            request: subtype_integration("S3-PutObject", "2.0"),
            expected: unsupported_subtype_operation_message("S3-PutObject"),
        },
        Row {
            case: "a value naming no action at all",
            request: subtype_integration("not-an-action", "2.0"),
            expected: unsupported_subtype_operation_message("not-an-action"),
        },
        Row {
            case: "an HTTP proxy, which names no operation",
            request: json!({
                "integrationType": "HTTP_PROXY",
                "integrationMethod": "GET",
                "integrationUri": "https://example.com/backend",
                "payloadFormatVersion": "2.0"
            }),
            expected: "PayloadFormatVersion 2.0 is not supported for integration of type \
                       HTTP_PROXY"
                .to_string(),
        },
        Row {
            case: "a Lambda proxy, which names a function rather than an operation",
            request: json!({
                "integrationType": "AWS_PROXY",
                "integrationUri":
                    "arn:aws:lambda:eu-west-1:000000000000:function:handler",
                "payloadFormatVersion": "9.9"
            }),
            expected: "PayloadFormatVersion 9.9 is not supported for integration of type \
                       AWS_PROXY"
                .to_string(),
        },
    ];

    let emulator = emulator();
    for (index, row) in rows.iter().enumerate() {
        let api_id = http_api(&emulator, row.case, &format!("subtype-named-{index}")).await;
        let answer = call(
            &emulator,
            "POST",
            &format!("/v2/apis/{api_id}/integrations"),
            Some(row.request.clone()),
        )
        .await;
        assert_refusal(row.case, "BadRequestException", &row.expected, &answer);
    }
}

/// An IMPORT reaches the same gate, so the reason it reports for the integration it could
/// not create is the create's sentence — the operation, not the version — and the
/// integration is created only at the supported version.
#[tokio::test]
async fn an_imported_subtype_integration_is_held_to_the_same_version_and_sentence() {
    let emulator = emulator();
    for subtype in ["EventBridge-PutEvents", "StepFunctions-StopExecution"] {
        let definition = |version: &str| {
            json!({
                "openapi": "3.0.1",
                "info": { "title": format!("import-{subtype}-{version}") },
                "paths": {
                    "/send": {
                        "post": {
                            "x-amazon-apigateway-integration": {
                                "type": "aws_proxy",
                                "integrationSubtype": subtype,
                                "payloadFormatVersion": version,
                                "credentials": "arn:aws:iam::000000000000:role/apigw",
                                "requestParameters": required_parameters(subtype)
                            }
                        }
                    }
                }
            })
            .to_string()
        };

        // A problem with one path's integration is a WARNING carrying the reason that path's
        // integration was not created (see `api_import_integration_warnings`), and the reason
        // is the sentence the create answers.
        let (status, imported) = import(&emulator, "", &definition("2.0")).await;
        assert_eq!(
            status, 200,
            "case {subtype:?}: expected 200 from ImportApi, got {status} {imported}"
        );
        let expected_warning = format!(
            "Unable to create integration for resource at path 'POST /send': {}. Ignoring.",
            unsupported_subtype_operation_message(subtype)
        );
        let warnings: Vec<String> = imported["warnings"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .filter_map(|entry| entry.as_str().map(ToString::to_string))
            .collect();
        assert_eq!(
            warnings,
            vec![expected_warning],
            "case {subtype:?}: expected the warning naming the unsupported operation, \
             got {imported}"
        );
        let api_id = as_str(&imported, "apiId");
        let integrations = stored_integrations(&emulator, &api_id).await;
        assert!(
            integrations.is_empty(),
            "case {subtype:?}: the skipped integration must not be created, got {integrations:?}"
        );

        // The same definition at the one supported version imports the integration.
        let (status, imported) = import(&emulator, "", &definition(ONLY_SUPPORTED_VERSION)).await;
        assert_eq!(
            status, 200,
            "case {subtype:?}: expected 200 from ImportApi at {ONLY_SUPPORTED_VERSION}, \
             got {status} {imported}"
        );
        let api_id = as_str(&imported, "apiId");
        let integrations = stored_integrations(&emulator, &api_id).await;
        assert_eq!(
            integrations.len(),
            1,
            "case {subtype:?}: the integration must be created at \
             {ONLY_SUPPORTED_VERSION}, got {integrations:?}"
        );
        let stored = integrations.values().next().cloned().unwrap_or(Value::Null);
        assert_eq!(
            as_str(&stored, "integrationSubtype"),
            subtype,
            "case {subtype:?}: the created integration must carry the subtype, got {stored}"
        );
    }
}
