// SPDX-License-Identifier: CC0-1.0

//! What a deployed method whose integration INVOKES a Lambda function under the role its
//! `Integration$credentials` names answers when that role may not make the invocation.
//!
//! The rule under test, one level above the recorded case:
//!
//! > `Integration$credentials` is "the credentials required for the integration … To specify an
//! > IAM role, specify the role's Amazon Resource Name (ARN)", and the integration types that
//! > name a function are the two `IntegrationType` words for the "Lambda function-invoking
//! > action" (`AWS`, "for integrating the API method request with an AWS service action,
//! > including the Lambda function-invoking action", and `AWS_PROXY`, "for integrating the API
//! > method request with the Lambda function-invoking action with the client request passed
//! > through as-is") — so that call is an INVOCATION API Gateway makes under the role, not a
//! > request it carries to a service and hands the method whatever that service answered. An
//! > invocation the role is not allowed (`lambda:InvokeFunction` on the function the `uri`
//! > names) therefore runs no function and leaves NO backend answer for an integration response
//! > to map: the request is answered the way every integration the stage could not perform is,
//! > through the api's `API_CONFIGURATION_ERROR` gateway response — `500` with
//! > `{"message": "Internal server error"}` — and the refusal is stated as the configuration
//! > error of the request's own execution log, never in the body the client is served.
//!
//! The rows span what the rule generalises over: WHICH shape of the role's permissions
//! withholds the invocation (a grant on another function, a grant of another action, an explicit
//! `Deny` over a wildcard allow, and a role carrying no policy at all), each driven through BOTH
//! integration types that name a function — with the role that allows the invocation on that
//! function as the control each is told apart from. The recorded case is one row: one of the
//! withholding shapes, answered `500`.
//!
//! The boundary of the rule is a sibling suite's: a call this plane CARRIES to a service is
//! answered by that service, so a role that withholds it earns the service's own refusal as a
//! backend answer the integration responses map ([`crate::dynamodb_service_integration`],
//! [`crate::sns_service_integration`]). Nothing here changes that.
//!
//! Only a cross-service suite can pin this: the api, its stage and the execution logging are API
//! Gateway's, the invoked function is AWS Lambda's, the role and its policies are AWS IAM's, and
//! the group the trace lands in is CloudWatch Logs' — all four on ONE engine, as
//! `core/router/src/lib.rs` mounts them. The trace is read back through CloudWatch Logs' own
//! `FilterLogEvents`, so what is asserted is what a client reading the group holds.

use base64::Engine as _;
use serde_json::{json, Value};

use crate::account_logging_role::{create_role, install_cloudwatch_role, role_arn, trusting};
use crate::dynamodb_service_integration::given_role;
use crate::execute_api_data_plane::{
    deploy, integration_response, invoke, method_response, put_integration, put_method,
};
use crate::proxy_binary_media_types::{
    lambda, member, package, wait_until_active, FUNCTION_TIMEOUT, HANDLER, REGION, ROLE,
};
use crate::rest_api_lifecycle::{
    create_api, gateway_with_iam_logs_and_lambda, resource_under, Gateway,
};
use crate::stage_access_logging::{execution_log_group, gate_execution_logging, trace_of};

/// The stage each api is deployed to.
const STAGE: &str = "live";

/// The function every integration of this suite addresses.
const FUNCTION: &str = "credentials-role-invoked";

/// The account's CloudWatch role, which API Gateway writes a stage's execution log as: nothing
/// is delivered before it is installed.
const CLOUDWATCH_ROLE: &str = "apigw-credentials-role-logs";

/// The action an identity-based policy has to allow for the invocation to be made under the
/// role: `Invoke` "requires permission for the `lambda:InvokeFunction` action".
const INVOKE_ACTION: &str = "lambda:InvokeFunction";

/// An action of the same service that is NOT that one, so a role allowed only it is allowed no
/// invocation.
const OTHER_ACTION: &str = "lambda:GetFunction";

/// A function of this account the integrations do not address, for the row whose role is granted
/// the invocation somewhere else.
const OTHER_FUNCTION: &str = "another-function";

/// The status and body API Gateway answers a request whose integration it could not perform
/// with: the api's `API_CONFIGURATION_ERROR` gateway response, whose default body the service
/// serializes itself — a space after the member separator.
const CONFIGURATION_ERROR: (u16, &str) = (500, r#"{"message": "Internal server error"}"#);

/// The words API Gateway opens the execution-log record of such a request with. What follows the
/// colon is the refusal itself.
const CONFIGURATION_ERROR_LINE: &str = "Execution failed due to configuration error:";

/// The ONE handler every method behind this suite runs. It serves both integration types from one
/// deployment package: the NON-PROXY integration hands it the document its request template
/// rendered (which carries `marker`), and the proxy type hands it the whole method request, whose
/// `m` query parameter carries the same value — so a served row is told apart from a withheld one
/// by the marker reaching the client either way.
const HANDLER_SOURCE: &str = r#"
import json


def lambda_handler(event, context):
    if "marker" in event:
        return {"ran": True, "marker": event["marker"]}
    query = event.get("queryStringParameters") or {}
    return {
        "statusCode": 200,
        "headers": {"Content-Type": "application/json"},
        "body": json.dumps({"ran": True, "marker": query.get("m")}),
    }
"#;

/// The integration request template the NON-PROXY method renders the function's event from:
/// `$input.params(x)` "returns the method request parameter value", so the event carries a value
/// of the REQUEST.
const REQUEST_TEMPLATE: &str = r#"{"marker":"$input.params('m')"}"#;

/// What the role one row's integration names is allowed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Permissions {
    /// The invoking action on the function the integration addresses.
    InvokeThisFunction,
    /// The invoking action, on ANOTHER function of this account.
    InvokeAnotherFunction,
    /// A different action of the same service, on this function.
    AnotherAction,
    /// The invoking action over every resource, and an explicit `Deny` of it on this function.
    InvokeDenied,
    /// Nothing at all: a role carrying no identity-based policy.
    Nothing,
}

impl Permissions {
    /// The name of the role this shape of permissions is held under.
    fn role_name(self) -> &'static str {
        match self {
            Self::InvokeThisFunction => "apigw-invoke-this-function",
            Self::InvokeAnotherFunction => "apigw-invoke-another-function",
            Self::AnotherAction => "apigw-another-action",
            Self::InvokeDenied => "apigw-invoke-denied",
            Self::Nothing => "apigw-no-policy",
        }
    }

    /// The inline policy document the role carries, or `None` for the role that carries none.
    fn document(self, function_arn: &str, other_function_arn: &str) -> Option<Value> {
        let statements = match self {
            Self::InvokeThisFunction => vec![json!({
                "Effect": "Allow",
                "Action": INVOKE_ACTION,
                "Resource": function_arn,
            })],
            Self::InvokeAnotherFunction => vec![json!({
                "Effect": "Allow",
                "Action": INVOKE_ACTION,
                "Resource": other_function_arn,
            })],
            Self::AnotherAction => vec![json!({
                "Effect": "Allow",
                "Action": OTHER_ACTION,
                "Resource": function_arn,
            })],
            Self::InvokeDenied => vec![
                json!({ "Effect": "Allow", "Action": INVOKE_ACTION, "Resource": "*" }),
                json!({
                    "Effect": "Deny",
                    "Action": INVOKE_ACTION,
                    "Resource": function_arn,
                }),
            ],
            Self::Nothing => return None,
        };
        Some(json!({ "Version": "2012-10-17", "Statement": statements }))
    }

    /// Whether these permissions admit the invocation.
    fn admits_the_invocation(self) -> bool {
        self == Self::InvokeThisFunction
    }

    /// The path part of the resource whose method is made under this role.
    fn path_part(self) -> &'static str {
        match self {
            Self::InvokeThisFunction => "allowed",
            Self::InvokeAnotherFunction => "other-resource",
            Self::AnotherAction => "other-action",
            Self::InvokeDenied => "denied",
            Self::Nothing => "no-policy",
        }
    }
}

/// Every shape of permissions the rows are driven over.
const PERMISSIONS: &[Permissions] = &[
    Permissions::InvokeThisFunction,
    Permissions::InvokeAnotherFunction,
    Permissions::AnotherAction,
    Permissions::InvokeDenied,
    Permissions::Nothing,
];

/// The two integration types whose `uri` names the Lambda function-invoking action, each driven
/// over every shape of permissions above.
const TYPES: [&str; 2] = ["AWS", "AWS_PROXY"];

/// Create the one function every integration addresses, answering its ARN.
///
/// It carries NO resource-based policy, which is asserted: every row below is therefore decided
/// by the ROLE its integration names and by nothing else.
async fn given_function(gateway: &Gateway) -> String {
    let created = lambda(
        &gateway.router,
        "POST",
        "/2015-03-31/functions",
        Some(json!({
            "FunctionName": FUNCTION,
            "Role": ROLE,
            "Runtime": "python3.12",
            "Handler": HANDLER,
            "Timeout": FUNCTION_TIMEOUT,
            "Code": {
                "ZipFile": base64::engine::general_purpose::STANDARD
                    .encode(package(HANDLER_SOURCE)),
            },
        })),
    )
    .await;
    assert_eq!(
        created.status,
        201,
        "setup CreateFunction: expected 201, got {} with {:?}",
        created.status,
        created.text()
    );
    let arn = member("CreateFunction", &created.json(), "FunctionArn");
    wait_until_active(&gateway.router, FUNCTION).await;
    let policy = lambda(
        &gateway.router,
        "GET",
        &format!("/2015-03-31/functions/{FUNCTION}/policy"),
        None,
    )
    .await;
    assert_eq!(
        policy.status,
        404,
        "setup GetPolicy: the function must grant nobody the invocation, got {} with {:?}",
        policy.status,
        policy.text()
    );
    arn
}

/// The role each shape of permissions is held under, created through IAM's own calls.
///
/// Every role lets `apigateway.amazonaws.com` assume it, so what a row shows is the PERMISSIONS
/// in force on it rather than a role nothing can assume.
async fn given_roles(gateway: &Gateway, function_arn: &str, other_function_arn: &str) {
    for permissions in PERMISSIONS {
        let name = permissions.role_name();
        match permissions.document(function_arn, other_function_arn) {
            Some(document) => {
                given_role(gateway, name, document).await;
            }
            None => {
                create_role(gateway, name, "/", &trusting("apigateway.amazonaws.com")).await;
            }
        }
    }
}

/// One api of `integration_type`, carrying one method per shape of permissions — each under the
/// role that shape is held by — deployed to [`STAGE`] with its execution log on. Answers the api
/// id.
async fn deployed(gateway: &Gateway, integration_type: &str, function_arn: &str) -> String {
    let (api, root) = create_api(
        gateway,
        &format!("credentials-role-{}", integration_type.to_lowercase()),
    )
    .await;
    for permissions in PERMISSIONS {
        let resource = resource_under(gateway, &api, &root, permissions.path_part()).await;
        put_method(
            gateway,
            &api,
            &resource,
            "GET",
            json!({ "authorizationType": "NONE" }),
        )
        .await;
        let mut integration = json!({
            "type": integration_type,
            "httpMethod": "POST",
            "uri": format!(
                "arn:aws:apigateway:{REGION}:lambda:path/2015-03-31/functions/\
                 {function_arn}/invocations"
            ),
            "credentials": role_arn("/", permissions.role_name()),
        });
        // Only the NON-PROXY type maps anything: the event its function is handed is the
        // integration request this template renders, and what the function returned is the
        // backend answer its one integration response maps. A proxy integration has neither to
        // consult, which is what makes it a proxy.
        if integration_type == "AWS" {
            integration["requestTemplates"] =
                json!({ "application/json": REQUEST_TEMPLATE });
        }
        put_integration(gateway, &api, &resource, "GET", integration).await;
        if integration_type == "AWS" {
            method_response(gateway, &api, &resource, "GET", "200", json!({})).await;
            integration_response(gateway, &api, &resource, "GET", "200", json!({})).await;
        }
    }
    deploy(gateway, &api, STAGE).await;
    // `INFO` writes the informational steps of serving a request beside the failure of one, so
    // the trace of a served row is there to be told apart from the trace of a withheld one.
    gate_execution_logging(&gateway.router, &api, STAGE, "INFO", false).await;
    api
}

/// RULE: an invocation the integration's `credentials` role is not allowed leaves no backend
/// answer at all — the api's `API_CONFIGURATION_ERROR` `500`, with the refusal in the stage's
/// execution log and in no part of the body the client is served — whichever shape of the role's
/// permissions withholds it and whichever integration type names the function; a role that
/// allows it on that function has the method served from the function's own run.
///
/// Driven on a MULTI-THREADED runtime, as the assembled emulator serves a request: the stage's
/// request awaits an invocation this same process answers.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_role_that_may_not_invoke_the_function_earns_the_configuration_error() {
    let gateway = gateway_with_iam_logs_and_lambda();
    install_cloudwatch_role(&gateway, CLOUDWATCH_ROLE).await;
    let function_arn = given_function(&gateway).await;
    let other_function_arn = format!(
        "arn:aws:lambda:{REGION}:{account}:function:{OTHER_FUNCTION}",
        account = engine::emulator_account_id(),
    );
    given_roles(&gateway, &function_arn, &other_function_arn).await;

    for integration_type in TYPES {
        let api = deployed(&gateway, integration_type, &function_arn).await;
        let group = execution_log_group(&api, STAGE);
        for permissions in PERMISSIONS {
            let case = format!("{integration_type} under {permissions:?}");
            let marker = format!("m-{}-{}", integration_type, permissions.path_part());
            let answered = invoke(
                &gateway,
                &api,
                "GET",
                &format!("/{STAGE}/{}?m={marker}", permissions.path_part()),
                &[("content-type", "application/json")],
            )
            .await;
            let request_id = answered
                .header("x-amzn-requestid")
                .unwrap_or_else(|| panic!("case {case:?}: the answer named no request id"))
                .to_string();
            let trace = trace_of(&gateway.router, &group, &request_id).await;
            let refusals: Vec<&String> = trace
                .iter()
                .filter(|record| record.contains(CONFIGURATION_ERROR_LINE))
                .collect();

            if permissions.admits_the_invocation() {
                assert_eq!(
                    answered.status, 200,
                    "case {case:?}: expected the method served from the function's own run, got \
                     {} with {:?}",
                    answered.status, answered.body
                );
                let document: Value = serde_json::from_str(&answered.body).unwrap_or(Value::Null);
                assert_eq!(
                    (document.get("ran"), document.get("marker")),
                    (Some(&json!(true)), Some(&json!(marker))),
                    "case {case:?}: expected the document the run produced for this request, got \
                     {:?}",
                    answered.body
                );
                assert!(
                    refusals.is_empty(),
                    "case {case:?}: expected no configuration error in this request's trace, got \
                     {refusals:?}"
                );
                continue;
            }

            assert_eq!(
                (answered.status, answered.body.as_str()),
                CONFIGURATION_ERROR,
                "case {case:?}: expected the gateway response of an integration that could not \
                 be performed, got {} with {:?}",
                answered.status,
                answered.body
            );
            // The refusal is the LOG's, so none of what it says may reach the client: not the
            // denial IAM words, not the action asked for, and not the role the call would have
            // been made under.
            for withheld in [
                "not authorized",
                INVOKE_ACTION,
                "assumed-role",
                permissions.role_name(),
                FUNCTION,
            ] {
                assert!(
                    !answered.body.contains(withheld),
                    "case {case:?}: expected {withheld:?} to stay out of the body the client is \
                     served, got {:?}",
                    answered.body
                );
            }
            // And the stage's own execution log states the configuration error, naming the
            // invocation that was withheld: the action, the function it addressed and the role it
            // would have been made under.
            assert_eq!(
                refusals.len(),
                1,
                "case {case:?}: expected exactly one record stating the configuration error of \
                 this request, got {trace:?}"
            );
            let stated = refusals[0];
            for named in [INVOKE_ACTION, function_arn.as_str(), permissions.role_name()] {
                assert!(
                    stated.contains(named),
                    "case {case:?}: expected the configuration error to name {named:?}, got \
                     {stated:?}"
                );
            }
        }
    }
}
