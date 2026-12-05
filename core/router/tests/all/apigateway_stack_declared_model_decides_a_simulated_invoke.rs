// SPDX-License-Identifier: CC0-1.0

//! A deployment that installs a toolkit's deployment role AND the REST API that role deploys,
//! in one stack: the role's AWS-PUBLISHED managed grant is attached, and the method's own
//! `AWS::ApiGateway::Model` then decides a SIMULATED invocation of it.
//!
//! The rule under test: **a policy ARN in AWS's own managed-policy namespace
//! (`arn:aws:iam::aws:policy<path><name>`) names a policy published for every account rather
//! than created in one, so every entry of a stack-declared role's `ManagedPolicyArns` is
//! attached and IAM — the only side that can say what a role carries — then reports it; and the
//! request validation a stack declares is enforced by the RECORDS API Gateway holds for the
//! method, so a method whose `requestValidatorId` names a validator declaring
//! `validateRequestBody` refuses, with HTTP 400 and API Gateway's `Invalid request body`, every
//! payload the `Model` its `requestModels` maps the request's content type to does not admit,
//! and serves only one the model admits — identically whether the call reached the deployed
//! stage over a socket or was simulated by `TestInvokeMethod`, which reads the same records.**
//!
//! Why the two halves are one suite: a client bootstraps the role estate and deploys the API
//! with the SAME toolkit, so a published grant the attach cannot resolve stops the deployment
//! before any method of the API exists to validate anything — the API's request validation is
//! only ever observed on an estate whose roles were provisionable. Three crates have to agree:
//! CloudFormation makes the attach per declared ARN and the API Gateway calls per declared
//! resource, IAM publishes the namespace and owns the role, and API Gateway holds the validator
//! and the model and decides the invoke. So the suite mounts the assembled service set the way
//! `core/router/src/lib.rs` does.
//!
//! The rows differ along what the rule generalises over: the KEYWORD of the model's schema the
//! payload violates (a required member it omits, a member of another type, a number below the
//! declared minimum, a string shorter than the declared minimum length, a member
//! `additionalProperties` forbids), the payload being a JSON document of the wrong type, not a
//! JSON document at all, or absent entirely, and — for the admitted half — a payload every
//! declared member satisfies. Each row is then driven through BOTH halves of the one stored
//! configuration, and the two answers must agree byte for byte.
//!
//! What this adds over its siblings: `cdk_bootstrap_roles_carry_their_published_managed_grants`
//! spans a bootstrap's role estate but declares no API, and
//! `cloudformation_rest_api_request_validation` drives a stack-declared validator from the
//! deployed stage only, over one invalid payload. Neither reaches the validator through
//! `TestInvokeMethod`, which is how a client checks a method it has just deployed, nor spans the
//! schema keywords a model is written out of.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::cloudformation_firehose_stream_stabilisation::wait_for_stack_status;
use crate::query_wire::{elements, form_encode, outputs_of};

/// The Region every request here is signed for, and so the Region the stack's resources belong
/// to.
const REGION: &str = "us-east-1";

/// The API versions the two awsQuery wires carry.
const CLOUDFORMATION_VERSION: &str = "2010-05-15";
const IAM_VERSION: &str = "2010-05-08";

/// The terminal status the deployment reaches.
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";

/// The content type the method maps its model to, and the media type every call here declares.
const JSON: &str = "application/json";

/// The stack the deployment installs, the stage it publishes and the resource path the method
/// is on.
const STACK: &str = "toolkit-deployed-order-intake";
const STAGE: &str = "prod";
const RESOURCE_PATH: &str = "orders";

/// The verb the validated method answers.
const VERB: &str = "POST";

/// The model's name. `CreateModel$name` "must be alphanumeric", so this is written in that
/// alphabet.
const MODEL_NAME: &str = "Order";

/// The body the `MOCK` integration behind the method renders for a call the validator admits.
const SERVED: &str = r#"{"accepted":true}"#;

/// The message API Gateway's request validation refuses a payload the method's model does not
/// admit with.
const INVALID_BODY: &str = "Invalid request body";

/// The name the stack declares its deployment role under, and the AWS-published grant that
/// role's `ManagedPolicyArns` names.
///
/// SOURCE for the ARN: the AWS Managed Policy Reference, which publishes
/// `AWSCloudFormationReadOnlyAccess` at the account root — the read-only half of the AWS
/// CloudFormation access family, which is the grant a deploying toolkit puts on the role it
/// reads a stack's template and events back as.
const DEPLOYMENT_ROLE: &str = "toolkit-deploy-action-role";
const CLOUDFORMATION_READ_ONLY: &str = "arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess";

/// One payload the rows drive both halves with.
struct Row {
    case: &'static str,
    /// The request payload, as a client sends it.
    payload: &'static str,
    /// The status the method answers it with.
    status: u16,
    /// The `message` a refusal carries, or `None` for a payload the model admits — which is
    /// served the integration's own body rather than a refusal.
    message: Option<&'static str>,
}

const ROWS: &[Row] = &[
    Row {
        case: "a payload every declared member of the model admits",
        payload: r#"{"sku":"sku-1","quantity":2}"#,
        status: 200,
        message: None,
    },
    Row {
        case: "a payload omitting a member the schema requires",
        payload: r#"{"sku":"sku-1"}"#,
        status: 400,
        message: Some(INVALID_BODY),
    },
    Row {
        case: "a payload whose member is of another type",
        payload: r#"{"sku":"sku-1","quantity":"two"}"#,
        status: 400,
        message: Some(INVALID_BODY),
    },
    Row {
        case: "a payload below the minimum the schema declares",
        payload: r#"{"sku":"sku-1","quantity":0}"#,
        status: 400,
        message: Some(INVALID_BODY),
    },
    Row {
        case: "a payload shorter than the minimum length the schema declares",
        payload: r#"{"sku":"","quantity":2}"#,
        status: 400,
        message: Some(INVALID_BODY),
    },
    Row {
        case: "a payload carrying a member the schema admits no additional property for",
        payload: r#"{"sku":"sku-1","quantity":2,"gift":true}"#,
        status: 400,
        message: Some(INVALID_BODY),
    },
    Row {
        case: "a payload that is a JSON document of another type",
        payload: r#"["sku-1"]"#,
        status: 400,
        message: Some(INVALID_BODY),
    },
    Row {
        case: "a payload that is not a JSON document at all",
        payload: "sku-1, quantity 2",
        status: 400,
        message: Some(INVALID_BODY),
    },
    Row {
        case: "no payload at all",
        payload: "",
        status: 400,
        message: Some(INVALID_BODY),
    },
];

/// The model's schema: the JSON Schema the template declares and the method's payload check
/// reads.
///
/// `CreateModel$schema` is "the schema for the model. For application/json models, this should
/// be JSON schema draft 4 model", so the document names that dialect and is written out of its
/// keywords — the required members, each member's type, a numeric minimum, a string minimum
/// length and the closed object `additionalProperties` declares — which is what the rows
/// violate one at a time.
fn model_schema() -> Value {
    json!({
        "$schema": "http://json-schema.org/draft-04/schema#",
        "title": MODEL_NAME,
        "type": "object",
        "required": ["sku", "quantity"],
        "properties": {
            "sku": { "type": "string", "minLength": 1 },
            "quantity": { "type": "integer", "minimum": 1 }
        },
        "additionalProperties": false
    })
}

/// One answered request: its status and its body verbatim.
struct Answered {
    status: u16,
    body: Bytes,
}

impl Answered {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).to_string()
    }

    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }
}

/// The emulator as it is ASSEMBLED, on one engine: the role CloudFormation creates is the role
/// IAM holds, and the validator and model it creates are the records API Gateway decides the
/// invoke by.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = aws_emulator_router::build_router(engine);
    // The suite exercises the services, not SigV4: a control-plane call carries a credential
    // scope so the router can name the target service, and the invoke of the published stage
    // carries none, as a client of one sends none.
    router.set_request_authentication(false);
    router
}

/// A SigV4 `Authorization` whose credential scope names `signing_name`, which is what routes
/// the request. The signature itself is never checked here.
fn authorization(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20260101/{REGION}/{signing_name}/\
         aws4_request, SignedHeaders=host, Signature=0000"
    )
}

/// Dispatch one request as it arrives on the wire.
async fn dispatch(
    router: &MultiServiceRouter,
    method: &str,
    host: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: Bytes,
) -> Answered {
    let mut builder = http::Request::builder()
        .method(method)
        .uri(format!("https://{host}{path}"))
        .header("host", host);
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }
    let response = router
        .dispatch(builder.body(body).expect("a well-formed request"))
        .await;
    let (parts, body) = response.into_parts();
    Answered {
        status: parts.status.as_u16(),
        body,
    }
}

/// One awsQuery call to `signing_name`, as the form body a client sends.
async fn query(
    router: &MultiServiceRouter,
    signing_name: &str,
    version: &str,
    action: &str,
    members: &[(&str, &str)],
) -> Answered {
    let mut form = format!("Action={action}&Version={version}");
    for (name, value) in members {
        form.push('&');
        form.push_str(&form_encode(name));
        form.push('=');
        form.push_str(&form_encode(value));
    }
    dispatch(
        router,
        "POST",
        &format!("{signing_name}.{REGION}.amazonaws.com"),
        "/",
        &[
            ("content-type", "application/x-www-form-urlencoded"),
            ("authorization", &authorization(signing_name)),
        ],
        Bytes::from(form),
    )
    .await
}

/// One CloudFormation call.
async fn cloudformation(
    router: &MultiServiceRouter,
    action: &str,
    members: &[(&str, &str)],
) -> Answered {
    query(router, "cloudformation", CLOUDFORMATION_VERSION, action, members).await
}

/// One IAM call.
async fn iam(router: &MultiServiceRouter, action: &str, members: &[(&str, &str)]) -> Answered {
    query(router, "iam", IAM_VERSION, action, members).await
}

/// One API Gateway control-plane call over its restJson1 wire.
async fn apigateway(
    router: &MultiServiceRouter,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> Answered {
    let payload = body.map(|value| value.to_string()).unwrap_or_default();
    dispatch(
        router,
        method,
        &format!("apigateway.{REGION}.amazonaws.com"),
        path,
        &[
            ("content-type", JSON),
            ("authorization", &authorization("apigateway")),
        ],
        Bytes::from(payload),
    )
    .await
}

/// One request to the DEPLOYED stage, at the invoke URL the stack published: the api's own
/// `execute-api` host, the stage and the resource path.
async fn invoke(router: &MultiServiceRouter, invoke_url: &str, payload: &str) -> Answered {
    let without_scheme = invoke_url
        .strip_prefix("https://")
        .or_else(|| invoke_url.strip_prefix("http://"))
        .unwrap_or(invoke_url);
    let (host, base) = match without_scheme.split_once('/') {
        Some((host, path)) => (host.to_string(), format!("/{path}")),
        None => (without_scheme.to_string(), String::new()),
    };
    dispatch(
        router,
        VERB,
        &host,
        &format!("{base}/{RESOURCE_PATH}"),
        &[("content-type", JSON)],
        Bytes::from(payload.to_owned()),
    )
    .await
}

/// The template the deployment installs: the toolkit's deployment role carrying the published
/// grant, the api, the model and the validator its method names, that method behind a `MOCK`
/// integration, and the deployment and stage publishing it.
fn template() -> String {
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Resources": {
            "DeploymentActionRole": {
                "Type": "AWS::IAM::Role",
                "Properties": {
                    "RoleName": DEPLOYMENT_ROLE,
                    "AssumeRolePolicyDocument": {
                        "Version": "2012-10-17",
                        "Statement": [{
                            "Effect": "Allow",
                            "Principal": { "Service": "cloudformation.amazonaws.com" },
                            "Action": "sts:AssumeRole"
                        }]
                    },
                    "ManagedPolicyArns": [CLOUDFORMATION_READ_ONLY]
                }
            },
            "Api": {
                "Type": "AWS::ApiGateway::RestApi",
                "Properties": {
                    "Name": format!("{STACK}-api"),
                    "EndpointConfiguration": { "Types": ["REGIONAL"] }
                }
            },
            "OrderModel": {
                "Type": "AWS::ApiGateway::Model",
                "Properties": {
                    "RestApiId": { "Ref": "Api" },
                    "Name": MODEL_NAME,
                    "ContentType": JSON,
                    "Schema": model_schema()
                }
            },
            "BodyValidator": {
                "Type": "AWS::ApiGateway::RequestValidator",
                "Properties": {
                    "RestApiId": { "Ref": "Api" },
                    "Name": format!("{STACK}-body"),
                    "ValidateRequestBody": true,
                    "ValidateRequestParameters": false
                }
            },
            "Orders": {
                "Type": "AWS::ApiGateway::Resource",
                "Properties": {
                    "RestApiId": { "Ref": "Api" },
                    "ParentId": { "Fn::GetAtt": ["Api", "RootResourceId"] },
                    "PathPart": RESOURCE_PATH
                }
            },
            "OrdersPost": {
                "Type": "AWS::ApiGateway::Method",
                "Properties": {
                    "RestApiId": { "Ref": "Api" },
                    "ResourceId": { "Ref": "Orders" },
                    "HttpMethod": VERB,
                    "AuthorizationType": "NONE",
                    "RequestValidatorId": { "Ref": "BodyValidator" },
                    "RequestModels": { JSON: { "Ref": "OrderModel" } },
                    "MethodResponses": [{ "StatusCode": "200" }],
                    "Integration": {
                        "Type": "MOCK",
                        "RequestTemplates": { JSON: "{\"statusCode\": 200}" },
                        "IntegrationResponses": [{
                            "StatusCode": "200",
                            "ResponseTemplates": { JSON: SERVED }
                        }]
                    }
                }
            },
            "Deployment": {
                "Type": "AWS::ApiGateway::Deployment",
                "DependsOn": ["OrdersPost"],
                "Properties": { "RestApiId": { "Ref": "Api" } }
            },
            "Stage": {
                "Type": "AWS::ApiGateway::Stage",
                "Properties": {
                    "RestApiId": { "Ref": "Api" },
                    "DeploymentId": { "Ref": "Deployment" },
                    "StageName": STAGE
                }
            }
        },
        "Outputs": {
            "ApiId": { "Value": { "Ref": "Api" } },
            "ResourceId": { "Value": { "Ref": "Orders" } },
            "ValidatorId": { "Value": { "Ref": "BodyValidator" } },
            "ModelName": { "Value": { "Ref": "OrderModel" } },
            "RoleName": { "Value": { "Ref": "DeploymentActionRole" } },
            "InvokeUrl": {
                "Value": {
                    "Fn::Sub": format!(
                        "https://${{Api}}.execute-api.${{AWS::Region}}.amazonaws.com/{STAGE}"
                    )
                }
            }
        }
    })
    .to_string()
}

/// The output `name` the settled stack published, which is what a client deploying it reads the
/// identity of a created resource from.
fn published(described: &str, name: &str) -> String {
    outputs_of(described)
        .get(name)
        .cloned()
        .unwrap_or_else(|| panic!("setup: the stack published no {name} output in {described}"))
}

#[tokio::test]
async fn a_stack_declared_model_decides_a_simulated_invoke_and_the_deployed_stage_alike() {
    let router = emulator();

    let created = cloudformation(
        &router,
        "CreateStack",
        &[
            ("StackName", STACK),
            ("TemplateBody", &template()),
            // The declaration names the role it creates, which is what this capability covers.
            ("Capabilities.member.1", "CAPABILITY_NAMED_IAM"),
        ],
    )
    .await;
    assert_eq!(
        created.status,
        200,
        "setup: expected HTTP 200 from CreateStack, got {} with {:?}",
        created.status,
        created.text()
    );
    let (reached, described) = wait_for_stack_status(&router, STACK, CREATE_COMPLETE).await;
    let failures = if reached == CREATE_COMPLETE {
        Vec::new()
    } else {
        let events = cloudformation(&router, "DescribeStackEvents", &[("StackName", STACK)]).await;
        elements(&events.text(), "ResourceStatusReason")
    };
    assert_eq!(
        reached, CREATE_COMPLETE,
        "setup: expected the deployment to reach {CREATE_COMPLETE}, got {described} with \
         resource failures {failures:?}"
    );

    // 1. The published grant the role's declaration named is one IAM really attached: the role
    //    is IAM's, so IAM's own read is the only evidence of what it carries.
    let role = published(&described, "RoleName");
    assert_eq!(
        role, DEPLOYMENT_ROLE,
        "setup: expected the stack to publish the declared role name, got {role:?}"
    );
    let attached = iam(&router, "ListAttachedRolePolicies", &[("RoleName", &role)]).await;
    assert_eq!(
        attached.status,
        200,
        "case \"the deployment role's grant\": expected HTTP 200 from \
         ListAttachedRolePolicies, got {} with {:?}",
        attached.status,
        attached.text()
    );
    let carried = elements(&attached.text(), "PolicyArn");
    assert_eq!(
        carried,
        vec![CLOUDFORMATION_READ_ONLY.to_string()],
        "case \"the deployment role's grant\": expected the role to carry exactly the published \
         ARN its declaration named, got {carried:?}"
    );

    // 2. The validator and the model the template declared are records API Gateway HOLDS, and
    //    the method really names them — the premise every row below is decided by.
    let api = published(&described, "ApiId");
    let resource = published(&described, "ResourceId");
    let validator = published(&described, "ValidatorId");
    let model = published(&described, "ModelName");
    assert_eq!(
        model, MODEL_NAME,
        "setup: expected the stack to publish the declared model name, got {model:?}"
    );

    let held = apigateway(
        &router,
        "GET",
        &format!("/restapis/{api}/requestvalidators/{validator}"),
        None,
    )
    .await;
    assert_eq!(
        held.status,
        200,
        "case \"the declared validator\": expected HTTP 200 from GetRequestValidator, got {} \
         with {:?}",
        held.status,
        held.text()
    );
    assert_eq!(
        held.json().get("validateRequestBody").and_then(Value::as_bool),
        Some(true),
        "case \"the declared validator\": expected validateRequestBody true, got {:?}",
        held.text()
    );

    let stored = apigateway(&router, "GET", &format!("/restapis/{api}/models/{model}"), None).await;
    assert_eq!(
        stored.status,
        200,
        "case \"the declared model\": expected HTTP 200 from GetModel, got {} with {:?}",
        stored.status,
        stored.text()
    );
    let schema: Value = stored
        .json()
        .get("schema")
        .and_then(Value::as_str)
        .map(|text| serde_json::from_str(text).unwrap_or(Value::Null))
        .unwrap_or(Value::Null);
    assert_eq!(
        schema,
        model_schema(),
        "case \"the declared model\": expected the schema the template declared, got {:?}",
        stored.text()
    );

    let method = apigateway(
        &router,
        "GET",
        &format!("/restapis/{api}/resources/{resource}/methods/{VERB}"),
        None,
    )
    .await;
    assert_eq!(
        method.status,
        200,
        "case \"the declared method\": expected HTTP 200 from GetMethod, got {} with {:?}",
        method.status,
        method.text()
    );
    let declared = method.json();
    assert_eq!(
        declared.get("requestValidatorId").and_then(Value::as_str),
        Some(validator.as_str()),
        "case \"the declared method\": expected the method to name the validator the stack \
         published, got {declared}"
    );
    assert_eq!(
        declared
            .get("requestModels")
            .and_then(|models| models.get(JSON))
            .and_then(Value::as_str),
        Some(model.as_str()),
        "case \"the declared method\": expected the method to map {JSON} to the model, got \
         {declared}"
    );

    // 3. Every row, through BOTH halves of that one configuration: the simulated invocation and
    //    a request to the deployed stage. The method's own model decides each, so the two
    //    answers are the same answer.
    let invoke_url = published(&described, "InvokeUrl");
    for row in ROWS {
        let case = row.case;
        let simulated = apigateway(
            &router,
            "POST",
            &format!("/restapis/{api}/resources/{resource}/methods/{VERB}"),
            Some(json!({
                "pathWithQueryString": format!("/{RESOURCE_PATH}"),
                "headers": { "Content-Type": JSON },
                "body": row.payload,
            })),
        )
        .await;
        assert_eq!(
            simulated.status,
            200,
            "case {case:?}: expected TestInvokeMethod itself to answer 200, got {} with {:?}",
            simulated.status,
            simulated.text()
        );
        let reported = simulated.json();
        let simulated_status = reported.get("status").and_then(Value::as_u64);
        assert_eq!(
            simulated_status,
            Some(u64::from(row.status)),
            "case {case:?}: expected the simulated invocation to report status {}, got {:?}",
            row.status,
            simulated.text()
        );
        let simulated_body = reported
            .get("body")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();

        let answered = invoke(&router, &invoke_url, row.payload).await;
        assert_eq!(
            answered.status, row.status,
            "case {case:?}: expected the deployed stage to answer {}, got {} with {:?}",
            row.status,
            answered.status,
            answered.text()
        );
        assert_eq!(
            answered.text(),
            simulated_body,
            "case {case:?}: expected the simulated invocation and the deployed stage to answer \
             one body, got {:?} simulated and {:?} served",
            simulated_body,
            answered.text()
        );

        match row.message {
            // A refused payload: the validator's own refusal, in API Gateway's wording for a
            // body the method's model does not admit.
            Some(expected) => {
                let served: Value = serde_json::from_str(&simulated_body).unwrap_or(Value::Null);
                assert_eq!(
                    served.get("message").and_then(Value::as_str),
                    Some(expected),
                    "case {case:?}: expected the request-validation message {expected:?}, got \
                     {simulated_body:?}"
                );
            }
            // An admitted payload: the integration behind the method answered it, so what comes
            // back is the body its own integration response renders.
            None => assert_eq!(
                simulated_body, SERVED,
                "case {case:?}: expected the integration's own body {SERVED:?}, got \
                 {simulated_body:?}"
            ),
        }
    }
}
