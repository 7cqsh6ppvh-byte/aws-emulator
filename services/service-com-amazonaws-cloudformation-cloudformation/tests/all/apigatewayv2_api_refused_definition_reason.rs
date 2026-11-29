// SPDX-License-Identifier: CC0-1.0

//! What an `AWS::ApiGatewayV2::Api` whose DEFINITION could not be carried over reports on its
//! `CREATE_FAILED` event, end to end over the awsQuery wire.
//!
//! RULE under test: **the `AWS::ApiGatewayV2::Api` provider does not pass a failed definition
//! through — it raises what it caught as its OWN exception, so the reason quotes the failure it
//! caught (the exception the v2 control plane's SDK raised for a definition that plane refused,
//! named and shaped by THAT provider's client; or the provider's own sentence for a reference it
//! could not read at all) closed by the diagnostic of the exception it raised that one as, which
//! identifies no service and no call — and the plugin has no mapping for that exception, so the
//! whole refusal is classified under the `HandlerErrorCode` for a service that FAILED rather
//! than as a request the provider found fault with.**
//!
//! Why it matters: tooling triages a rolled-back deployment by `HandlerErrorCode` and reads the
//! owning plane's own sentence out of the quoted message to report WHAT was wrong — here, which
//! warnings an import found or that a definition reference could not be read — so a reason that
//! quotes the service's sentence without the exception the handler raised it as, or classifies
//! it as a client-input error, sends that triage down the wrong path.
//!
//! The rows differ along what the rule generalises over: WHO the failure came from (the owning
//! control plane's refusal of the definition, and the provider's own read of a reference) and
//! WHICH refusal of that plane it was (an import that found warnings with `FailOnWarnings` set,
//! and a body that is no definition at all).
//!
//! `apigateway_rest_api_refused_create_reason.rs` owns the same question for the REST plane's
//! api, whose provider passes that service's refusal on with an attempt count; this suite is
//! about the v2 api's own provider.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::apigateway_vpc_link_resources::apigateway;
use crate::harness::{
    failed_resource_reason, is_a_request_id, quoted_and_class, settled_stack_status,
    wait_for_the_transition, REGION,
};
use crate::stack_lifecycle::{create_stack, router};

/// The status a resource its provider could not create records, the status the stack settles in
/// once that create has been rolled back, and the status a stack whose resources were all
/// created settles in.
const CREATE_FAILED: &str = "CREATE_FAILED";
const ROLLBACK_COMPLETE: &str = "ROLLBACK_COMPLETE";
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";

/// The `HandlerErrorCode` class every row falls in, a value of the model's own
/// `HandlerErrorCode` enum: the class a provider reports an exception it has no mapping for
/// under, which is what the exception this provider raises for a failed definition is.
const GENERAL_SERVICE_EXCEPTION: &str = "GeneralServiceException";

/// The name this provider's own SDK client reports the v2 control plane under, as the exception
/// it raises states it.
const APIGATEWAYV2_SERVICE: &str = "AmazonApiGatewayV2";

/// The exception class that plane answers a definition it will not take under
/// (`BadRequestException`, the modelled 400 of `ImportApi`).
const BAD_REQUEST_EXCEPTION: &str = "BadRequestException";

/// The diagnostic of the exception the HANDLER raised, which every row's quoted message closes
/// with: it identifies no service and no call, because the handler built it rather than
/// receiving it, and states that exception's own status and class.
const HANDLER_RAISED: &str = "(Service: null; Status Code: 404; Error Code: BadRequestException; \
                              Request ID: null; Proxy: null)";

/// The whole exception the provider raises for a definition reference it could not read: its own
/// sentence naming the property, then the diagnostic of the exception it raised, which
/// identified nothing.
const UNREADABLE_DEFINITION: &str = "Unable to parse BodyS3Location (Service: null; Status Code: \
                                     0; Error Code: null; Request ID: null; Proxy: null)";

/// An OpenAPI definition whose one operation declares `security` against a scheme the import can
/// build no authorizer from, so the import finds warnings — the definition the recorded case
/// submits, written here as the document it is.
fn warning_definition(name: &str) -> Value {
    json!({
        "openapi": "3.0.1",
        "info": { "title": name, "version": "1.0" },
        "components": {
            "securitySchemes": { "basicAuth": { "type": "http", "scheme": "basic" } },
        },
        "paths": {
            "/foo": {
                "get": {
                    "security": [{ "basicAuth": [] }],
                    "x-amazon-apigateway-integration": {
                        "type": "http_proxy",
                        "uri": "https://upstream.example.com",
                        "payloadFormatVersion": "1.0",
                    },
                },
            },
        },
    })
}

/// What the failure a row's declaration produces was, and so what its quoted message carries.
enum Caught {
    /// The owning control plane REFUSED the definition call: a fragment of that plane's own
    /// sentence, the status it answered and the code it answered with.
    Refused {
        sentence: &'static str,
        status: u16,
        code: &'static str,
    },
    /// The provider's OWN step failed, so the whole exception it caught is its own and no call
    /// was made.
    Raised { whole: &'static str },
}

/// One row: the property document the api is declared with, and what its failed event reports.
struct Row {
    case: &'static str,
    stack: &'static str,
    /// The `Properties` of the declared `AWS::ApiGatewayV2::Api`, built from the stack's name.
    properties: fn(&str) -> Value,
    caught: Caught,
}

/// The recorded case: a definition that produces import warnings, declared with the flag that
/// turns them into a refusal ("whether to rollback the API creation when a warning is
/// encountered", `ImportApi$FailOnWarnings`).
fn warnings_with_the_flag(stack: &str) -> Value {
    json!({
        "Body": warning_definition(&format!("{stack}-api")),
        "FailOnWarnings": true,
    })
}

/// A body that is no OpenAPI definition at all: the same plane refuses it for a reason of its
/// own, which the provider wraps exactly the same way.
fn not_a_definition(_stack: &str) -> Value {
    json!({ "Body": { "paths": {} } })
}

/// A definition the provider reads ITSELF, from an Amazon S3 object nothing holds: the step that
/// failed is its own, so nothing was asked of the owning plane at all.
fn definition_in_s3(_stack: &str) -> Value {
    json!({ "BodyS3Location": { "Bucket": "definitions", "Key": "openapi.json" } })
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a definition whose import found warnings, with FailOnWarnings set",
            stack: "apigwv2-api-reason-warnings",
            properties: warnings_with_the_flag,
            caught: Caught::Refused {
                sentence: "Warnings found during import:",
                status: 400,
                code: BAD_REQUEST_EXCEPTION,
            },
        },
        Row {
            case: "a body the plane cannot read as a definition at all",
            stack: "apigwv2-api-reason-unreadable",
            properties: not_a_definition,
            caught: Caught::Refused {
                sentence: "Unable to determine OAS version",
                status: 400,
                code: BAD_REQUEST_EXCEPTION,
            },
        },
        Row {
            case: "a definition reference the provider could not read out of Amazon S3",
            stack: "apigwv2-api-reason-s3-definition",
            properties: definition_in_s3,
            caught: Caught::Raised {
                whole: UNREADABLE_DEFINITION,
            },
        },
    ]
}

/// The template one row deploys: the declared api, and nothing else.
fn template(row: &Row) -> String {
    json!({
        "Resources": {
            "Api": {
                "Type": "AWS::ApiGatewayV2::Api",
                "Properties": (row.properties)(row.stack),
            },
        },
    })
    .to_string()
}

/// Hold one SDK diagnostic to the semicolon-separated shape this provider's client words: the
/// service as that client names it, the status the plane answered, the code it answered with,
/// the id of the call — in the FORM an answer of that plane carries one — and the proxy the
/// call was made through, which is none.
fn assert_proxied_diagnostic(case: &str, diagnostic: &str, status: u16, code: &str) {
    let fields = diagnostic
        .strip_prefix("(Service: ")
        .and_then(|rest| rest.strip_suffix(')'))
        .unwrap_or_else(|| {
            panic!("case {case:?}: expected the SDK's own diagnostic, got {diagnostic:?}")
        });
    let fields: Vec<&str> = fields.split("; ").collect();
    let request_id = fields
        .get(3)
        .and_then(|field| field.strip_prefix("Request ID: "))
        .unwrap_or_else(|| {
            panic!("case {case:?}: expected the id of the call, got {diagnostic:?}")
        });
    assert!(
        is_a_request_id(request_id),
        "case {case:?}: expected the id of the call in the form that plane's answers carry, got \
         {request_id:?}"
    );
    let expected = [
        APIGATEWAYV2_SERVICE.to_string(),
        format!("Status Code: {status}"),
        format!("Error Code: {code}"),
        format!("Request ID: {request_id}"),
        "Proxy: null".to_string(),
    ];
    assert_eq!(
        fields, expected,
        "case {case:?}: expected the fields this provider's SDK words, got {diagnostic:?}"
    );
}

/// How many apis Amazon API Gateway v2 holds (`GetApis`, `GET /v2/apis`).
async fn held_apis(case: &str, router: &MultiServiceRouter) -> usize {
    let (status, page) = apigateway(router, "GET", "/v2/apis").await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetApis must answer 200, got {status} {page}"
    );
    page.get("items").and_then(Value::as_array).map_or(0, Vec::len)
}

#[tokio::test]
async fn a_failed_definition_reports_the_exception_the_api_provider_raised() {
    for row in rows() {
        let case = row.case;
        let router = router();
        let (status_code, created) = create_stack(&router, row.stack, &template(&row), &[]).await;
        assert_eq!(
            status_code, 200,
            "case {case:?}: CreateStack must answer 200, got {status_code} {created}"
        );
        // The create's own terminal status, and the rollback's: both are on the stack's clock.
        wait_for_the_transition().await;
        wait_for_the_transition().await;

        let reason =
            failed_resource_reason(case, &router, REGION, row.stack, "Api", CREATE_FAILED).await;
        let (quoted, class) = quoted_and_class(case, &reason);
        assert_eq!(
            class, GENERAL_SERVICE_EXCEPTION,
            "case {case:?}: expected the class the plugin reports an exception it cannot map \
             under, got {class:?} in {reason:?}"
        );
        // Every row's quoted message closes with the diagnostic of the exception the HANDLER
        // raised, whatever it caught.
        let caught = quoted.strip_suffix(HANDLER_RAISED).unwrap_or_else(|| {
            panic!(
                "case {case:?}: expected the quoted message to close with the handler's own \
                 exception {HANDLER_RAISED:?}, got {quoted:?}"
            )
        });
        let caught = caught.trim_end();
        match row.caught {
            Caught::Refused {
                sentence,
                status,
                code,
            } => {
                let (plane_sentence, diagnostic) =
                    caught.rsplit_once(" (Service: ").unwrap_or_else(|| {
                        panic!(
                            "case {case:?}: expected the plane's own sentence and its SDK's \
                             diagnostic, got {caught:?}"
                        )
                    });
                assert!(
                    plane_sentence.contains(sentence),
                    "case {case:?}: expected the owning plane's own sentence carrying \
                     {sentence:?}, got {plane_sentence:?}"
                );
                assert_proxied_diagnostic(
                    case,
                    &format!("(Service: {diagnostic}"),
                    status,
                    code,
                );
            }
            // A step the provider took ITSELF: no call was made, so what it caught is its own
            // exception, whole, with no SDK diagnostic of a call nobody made.
            Caught::Raised { whole } => assert_eq!(
                caught, whole,
                "case {case:?}: expected the exception the provider raised for its own step, got \
                 {caught:?}"
            ),
        }

        // The stack rolled the failed create back, and the owning plane holds no api at all: a
        // refused definition leaves nothing behind.
        let settled = settled_stack_status(case, &router, REGION, row.stack).await;
        assert_eq!(
            settled, ROLLBACK_COMPLETE,
            "case {case:?}: expected the failed create to roll back, got {settled:?}"
        );
        assert_eq!(
            held_apis(case, &router).await,
            0,
            "case {case:?}: expected the owning plane to hold no api"
        );
    }
}

/// RULE (the other side of the flag): the warnings an import finds are a refusal only where the
/// declaration asked for one, so the SAME definition without `FailOnWarnings` deploys and the
/// api it describes exists.
#[tokio::test]
async fn the_same_definition_without_the_flag_deploys_the_api_it_describes() {
    let case = "a definition whose import finds warnings, with no FailOnWarnings";
    let stack = "apigwv2-api-reason-warnings-allowed";
    let router = router();
    let template = json!({
        "Resources": {
            "Api": {
                "Type": "AWS::ApiGatewayV2::Api",
                "Properties": { "Body": warning_definition(&format!("{stack}-api")) },
            },
        },
    })
    .to_string();
    let (status_code, created) = create_stack(&router, stack, &template, &[]).await;
    assert_eq!(
        status_code, 200,
        "case {case:?}: CreateStack must answer 200, got {status_code} {created}"
    );
    let settled = settled_stack_status(case, &router, REGION, stack).await;
    assert_eq!(
        settled, CREATE_COMPLETE,
        "case {case:?}: expected the stack to deploy, got {settled:?}"
    );
    assert_eq!(
        held_apis(case, &router).await,
        1,
        "case {case:?}: expected the owning plane to hold the api the definition describes"
    );
}
