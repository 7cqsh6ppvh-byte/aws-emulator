// SPDX-License-Identifier: CC0-1.0

//! The AUTHORIZER an `Api` event names for the method it becomes, judged against the api that
//! event is routed through.
//!
//! RULE under test: **an `Api` event's `Auth.Authorizer` is the authorization of the method the
//! `AWS::Serverless-2016-10-31` transform generates from it, and the only authorizations an api
//! provides are the sentinel that states none, the caller's own SigV4 credential — both of which
//! every api provides without declaring anything — and the authorizers declared under that api's
//! own `Auth.Authorizers`. An event naming anything else is a document the macro FAILS on, so
//! the operation that submitted it ends in its own failure carrying the macro's diagnostic and
//! deploys nothing; an event naming no authorizer at all states nothing about its method, which
//! the api's default authorizer then covers.**
//!
//! Why it matters: a name that belongs to no declared authorizer resolves against the imported
//! definition to no authorization at all, so a template with a typo in an authorizer name would
//! otherwise deploy that route open while the client reads a green deploy. Real CloudFormation
//! refuses the document instead, and the difference is exactly the authorization the template
//! asked for.
//!
//! The rows differ along what the rule generalises over: WHICH name the event states (one the api
//! declares, the two sentinels every api provides, a name no authorizer of the api carries, and no
//! `Auth` at all), what the api it is routed through declares (authorizers of its own, an `Auth`
//! with no `Authorizers` map, and no `Auth` whatever — which are the two sentences the macro
//! reports a name against), WHERE that api comes from (an `AWS::Serverless::Api` the event's
//! `RestApiId` names, and the IMPLICIT api an event naming none is routed through, which states
//! what the `Globals` section states for every api of its type), which KIND of authorizer is
//! declared (a Lambda authorizer and an Amazon Cognito user pool), which declaration carries the
//! event (a function and a state machine), and the route the event states — the method and path
//! the diagnostic names come from the event rather than being fixed text.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::apigateway_vpc_link_resources::apigateway;
use crate::change_set_lifecycle::settle_the_store;
use crate::harness::stack_own_events;
use crate::stack_lifecycle::{
    call, create_stack, describe_stack, kv, member, router_with_engine, xml_text, xml_unescape,
};
use crate::stack_resource_provisioning::stage_code_objects;

/// The macro the AWS Serverless Application Model is published as.
const TRANSFORM: &str = "AWS::Serverless-2016-10-31";

/// The two authorizations every api provides without declaring an authorizer for them: the
/// sentinel that states none, and the caller's own SigV4 credential.
const NO_AUTHORIZER: &str = "NONE";
const AWS_IAM: &str = "AWS_IAM";

/// The status a change set the macro failed on settles in.
const FAILED: &str = "FAILED";

/// How many reads a row gives a stack to reach its terminal status in: the stack is owed that
/// status once the transitions it opened are due, and only a read materialises them, so a client
/// polls — which is what this is.
const POLL_ATTEMPTS: usize = 20;

/// The function an authorizer calls and the user pool another authorizes against, named as
/// resources the template does not declare: what the `Auth` expansion writes is the value the
/// declaration stated.
const AUTHORIZER_FUNCTION: &str = "arn:aws:lambda:us-east-1:000000000000:function:guard";
const USER_POOL: &str = "arn:aws:cognito-idp:us-east-1:000000000000:userpool/us-east-1_abcDEF123";

/// The two kinds of authorizer a declaration states, under the names the rows name them by.
fn lambda_authorizers() -> Value {
    json!({ "Gate": { "FunctionArn": AUTHORIZER_FUNCTION } })
}

fn pool_authorizers() -> Value {
    json!({ "Pool": { "UserPoolArn": USER_POOL } })
}

/// A SAM template body: the transform, the resources, and the `Globals` section where the row
/// states one.
fn template(resources: Value, globals: Option<Value>) -> String {
    let mut document = json!({ "Transform": TRANSFORM, "Resources": resources });
    if let Some(globals) = globals {
        document["Globals"] = globals;
    }
    document.to_string()
}

/// One `AWS::Serverless::Api` declaration, with the `Auth` the row states where it states one.
fn serverless_api(auth: Option<Value>) -> Value {
    let mut properties = json!({ "StageName": "live" });
    if let Some(auth) = auth {
        properties["Auth"] = auth;
    }
    json!({ "Type": "AWS::Serverless::Api", "Properties": properties })
}

/// One `Api` event: the route it states, the api it is routed through (`None` for the implicit
/// one), and the `Auth` it states for its own method where it states one.
fn api_event(path: &str, method: &str, api: Option<&str>, auth: Option<Value>) -> Value {
    let mut properties = json!({ "Path": path, "Method": method });
    if let Some(api) = api {
        properties["RestApiId"] = json!({ "Ref": api });
    }
    if let Some(auth) = auth {
        properties["Auth"] = auth;
    }
    json!({ "Type": "Api", "Properties": properties })
}

/// One `AWS::Serverless::Function` whose code lives in Amazon S3, with the events it is
/// triggered by.
fn function(logical_id: &str, events: Value) -> Value {
    json!({
        "Type": "AWS::Serverless::Function",
        "Properties": {
            "Handler": "index.handler",
            "Runtime": "python3.12",
            "CodeUri": format!("s3://sam-event-auth-code/{logical_id}.zip"),
            "Events": events,
        },
    })
}

/// One `AWS::Serverless::StateMachine` with the events it is triggered by: the other declaration
/// whose `Events` an `Api` entry may sit in.
fn state_machine(events: Value) -> Value {
    json!({
        "Type": "AWS::Serverless::StateMachine",
        "Properties": {
            "Definition": {
                "StartAt": "Done",
                "States": { "Done": { "Type": "Succeed" } },
            },
            "Events": events,
        },
    })
}

/// The whole diagnostic the macro's failure is reported in, around one cause.
fn transform_failure(cause: &str) -> String {
    format!(
        "Transform {TRANSFORM} failed with: Invalid Serverless Application Specification \
         document. Number of errors found: 1. {cause}"
    )
}

/// The cause the macro reports for an event naming an authorizer an api that declares SOME does
/// not hold, named by the declaration and the event it is about and carrying the event's own
/// route.
fn not_in_the_authorizers(
    resource: &str,
    event: &str,
    authorizer: &str,
    method: &str,
    path: &str,
) -> String {
    format!(
        "Resource with id [{resource}] is invalid. Event with id [{event}] is invalid. Unable \
         to set Authorizer [{authorizer}] on API method [{method}] for path [{path}] because it \
         wasn't defined in the API's Authorizers."
    )
}

/// The cause the macro reports for an event naming an authorizer where the api declares NONE at
/// all: an api that declares no authorizer could resolve no named requirement whatever.
fn no_authorizers_at_all(
    resource: &str,
    event: &str,
    authorizer: &str,
    method: &str,
    path: &str,
) -> String {
    format!(
        "Resource with id [{resource}] is invalid. Event with id [{event}] is invalid. Unable \
         to set Authorizer [{authorizer}] on API method [{method}] for path [{path}] because \
         the related API does not define any Authorizers."
    )
}

/// One row: the document, and the cause the macro fails it with — `None` for one it processes.
struct Row {
    case: &'static str,
    stack: &'static str,
    template: String,
    cause: Option<String>,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "an event naming an authorizer the api it is routed through declares",
            stack: "sam-event-auth-declared",
            template: template(
                json!({
                    "Web": serverless_api(Some(json!({ "Authorizers": lambda_authorizers() }))),
                    "Place": function(
                        "Place",
                        json!({
                            "Post": api_event(
                                "/orders",
                                "post",
                                Some("Web"),
                                Some(json!({ "Authorizer": "Gate" })),
                            ),
                        }),
                    ),
                }),
                None,
            ),
            cause: None,
        },
        Row {
            case: "an event naming an authorizer the api declares none like",
            stack: "sam-event-auth-undeclared",
            template: template(
                json!({
                    "Web": serverless_api(Some(json!({ "Authorizers": lambda_authorizers() }))),
                    "Place": function(
                        "Place",
                        json!({
                            "Post": api_event(
                                "/orders",
                                "post",
                                Some("Web"),
                                Some(json!({ "Authorizer": "Gaet" })),
                            ),
                        }),
                    ),
                }),
                None,
            ),
            cause: Some(not_in_the_authorizers(
                "Place", "Post", "Gaet", "post", "/orders",
            )),
        },
        Row {
            case: "an event naming an authorizer where the api's Auth declares no Authorizers \
                   map at all",
            stack: "sam-event-auth-no-map",
            template: template(
                json!({
                    "Web": serverless_api(Some(json!({ "DefaultAuthorizer": AWS_IAM }))),
                    "Place": function(
                        "Place",
                        json!({
                            "Secured": api_event(
                                "/secured",
                                "get",
                                Some("Web"),
                                Some(json!({ "Authorizer": "Gate" })),
                            ),
                        }),
                    ),
                }),
                None,
            ),
            cause: Some(no_authorizers_at_all(
                "Place", "Secured", "Gate", "get", "/secured",
            )),
        },
        Row {
            case: "an event naming an authorizer where the api states no Auth whatever",
            stack: "sam-event-auth-no-auth",
            template: template(
                json!({
                    "Web": serverless_api(None),
                    "Ship": function(
                        "Ship",
                        json!({
                            "Patch": api_event(
                                "/shipments/{id}",
                                "patch",
                                Some("Web"),
                                Some(json!({ "Authorizer": "Pool" })),
                            ),
                        }),
                    ),
                }),
                None,
            ),
            cause: Some(no_authorizers_at_all(
                "Ship",
                "Patch",
                "Pool",
                "patch",
                "/shipments/{id}",
            )),
        },
        Row {
            case: "an event on the implicit api naming an authorizer the Globals section \
                   declares for every api",
            stack: "sam-event-auth-implicit-declared",
            template: template(
                json!({
                    "Place": function(
                        "Place",
                        json!({
                            "Get": api_event(
                                "/orders",
                                "get",
                                None,
                                Some(json!({ "Authorizer": "Pool" })),
                            ),
                        }),
                    ),
                }),
                Some(json!({ "Api": { "Auth": { "Authorizers": pool_authorizers() } } })),
            ),
            cause: None,
        },
        Row {
            case: "an event on the implicit api naming an authorizer the Globals section does \
                   not declare",
            stack: "sam-event-auth-implicit-undeclared",
            template: template(
                json!({
                    "Place": function(
                        "Place",
                        json!({
                            "Get": api_event(
                                "/orders",
                                "get",
                                None,
                                Some(json!({ "Authorizer": "Gate" })),
                            ),
                        }),
                    ),
                }),
                Some(json!({ "Api": { "Auth": { "Authorizers": pool_authorizers() } } })),
            ),
            cause: Some(not_in_the_authorizers(
                "Place", "Get", "Gate", "get", "/orders",
            )),
        },
        Row {
            case: "an event opting out with the sentinel where the api declares no authorizer",
            stack: "sam-event-auth-sentinel",
            template: template(
                json!({
                    "Web": serverless_api(Some(json!({ "DefaultAuthorizer": AWS_IAM }))),
                    "Place": function(
                        "Place",
                        json!({
                            "Get": api_event(
                                "/open",
                                "get",
                                Some("Web"),
                                Some(json!({ "Authorizer": NO_AUTHORIZER })),
                            ),
                        }),
                    ),
                }),
                None,
            ),
            cause: None,
        },
        Row {
            case: "an event naming the caller's own credential where the api declares no \
                   authorizer",
            stack: "sam-event-auth-caller-credential",
            template: template(
                json!({
                    "Web": serverless_api(None),
                    "Place": function(
                        "Place",
                        json!({
                            "Get": api_event(
                                "/signed",
                                "get",
                                Some("Web"),
                                Some(json!({ "Authorizer": AWS_IAM })),
                            ),
                        }),
                    ),
                }),
                None,
            ),
            cause: None,
        },
        Row {
            case: "an event that states no Auth of its own, which the api's default covers",
            stack: "sam-event-auth-states-none",
            template: template(
                json!({
                    "Web": serverless_api(Some(json!({ "DefaultAuthorizer": AWS_IAM }))),
                    "Place": function(
                        "Place",
                        json!({ "Get": api_event("/inherit", "get", Some("Web"), None) }),
                    ),
                }),
                None,
            ),
            cause: None,
        },
        Row {
            case: "a state machine's Api event naming an authorizer the api does not declare",
            stack: "sam-event-auth-state-machine",
            template: template(
                json!({
                    "Web": serverless_api(Some(json!({ "Authorizers": pool_authorizers() }))),
                    "Flow": state_machine(json!({
                        "Put": api_event(
                            "/flows/{id}",
                            "put",
                            Some("Web"),
                            Some(json!({ "Authorizer": "Gate" })),
                        ),
                    })),
                }),
                None,
            ),
            cause: Some(not_in_the_authorizers(
                "Flow",
                "Put",
                "Gate",
                "put",
                "/flows/{id}",
            )),
        },
    ]
}

/// Submit one row's document as a CREATE change set on a shell stack of its own and answer what
/// the change set reports: its status and its reason.
///
/// A change set is what plans a document without deploying it, so this is where the whole table
/// is read: the transform runs on the submitted template either way, and a failure of it is
/// reported as the change set's own.
async fn planned(
    router: &MultiServiceRouter,
    engine: &Arc<engine::InMemoryEngine>,
    row: &Row,
) -> (String, String) {
    let case = row.case;
    let (code, body) = call(
        router,
        "CreateChangeSet",
        &[
            member("StackName", row.stack),
            member("ChangeSetName", "plan"),
            member("ChangeSetType", "CREATE"),
            member("TemplateBody", &row.template),
            member("Capabilities.member.1", "CAPABILITY_AUTO_EXPAND"),
            member("Capabilities.member.2", "CAPABILITY_IAM"),
        ],
    )
    .await;
    assert_eq!(
        code, 200,
        "case {case:?}: a transform failure is no bad request, got {code} {body}"
    );
    settle_the_store(router, engine).await;
    let (code, described) = call(
        router,
        "DescribeChangeSet",
        &[
            member("StackName", row.stack),
            member("ChangeSetName", "plan"),
        ],
    )
    .await;
    assert_eq!(
        code, 200,
        "case {case:?}: DescribeChangeSet must answer 200, got {code} {described}"
    );
    (
        xml_text(&described, "Status").unwrap_or_default(),
        xml_text(&described, "StatusReason")
            .map(|reason| xml_unescape(&reason))
            .unwrap_or_default(),
    )
}

#[tokio::test]
async fn an_event_naming_an_authorizer_its_api_does_not_provide_fails_the_transform() {
    for row in rows() {
        let case = row.case;
        // A router of its own per row: what each case is about is its own document.
        let (router, engine) = router_with_engine();
        let (status, reason) = planned(&router, &engine, &row).await;
        match &row.cause {
            Some(cause) => {
                let expected = transform_failure(cause);
                assert_eq!(
                    (status.as_str(), reason.as_str()),
                    (FAILED, expected.as_str()),
                    "case {case:?}: expected the macro's own diagnostic {expected:?}, got \
                     ({status:?}, {reason:?})"
                );
            }
            None => assert_eq!(
                status, "CREATE_COMPLETE",
                "case {case:?}: expected the document to be planned, got ({status:?}, \
                 {reason:?})"
            ),
        }
    }
}

/// Deploy one row's template and poll the stack to a terminal status, answering that read's
/// `DescribeStacks` body.
///
/// Each poll pulls the transitions the store owes into the past and lets an ordinary read
/// materialise them, so the row waits for the stack's CONDITION rather than for the clock.
async fn deployed(
    router: &MultiServiceRouter,
    engine: &Arc<engine::InMemoryEngine>,
    row: &Row,
) -> String {
    let case = row.case;
    stage_code_objects(router, case, &row.template).await;
    let (code, body) = create_stack(
        router,
        row.stack,
        &row.template,
        &kv(&[
            ("Capabilities.member.1", "CAPABILITY_IAM"),
            ("Capabilities.member.2", "CAPABILITY_AUTO_EXPAND"),
        ]),
    )
    .await;
    assert_eq!(
        code, 200,
        "case {case:?}: CreateStack must answer 200 — a transform failure is the STACK's — got \
         {code} {body}"
    );
    let mut described = String::new();
    for _ in 0..POLL_ATTEMPTS {
        settle_the_store(router, engine).await;
        let (code, body) = describe_stack(router, row.stack).await;
        assert_eq!(
            code, 200,
            "case {case:?}: DescribeStacks must answer 200, got {code} {body}"
        );
        described = body;
        if !xml_text(&described, "StackStatus")
            .unwrap_or_default()
            .ends_with("_IN_PROGRESS")
        {
            break;
        }
    }
    described
}

/// The REST APIs API Gateway holds (`GET /restapis`), as that operation's `item` member carries
/// them.
async fn held_apis(router: &MultiServiceRouter, case: &str) -> Vec<Value> {
    let (code, document) = apigateway(router, "GET", "/restapis").await;
    assert_eq!(
        code, 200,
        "case {case:?}: GetRestApis must answer 200, got {code} {document}"
    );
    document
        .get("item")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

#[tokio::test]
async fn a_stack_whose_event_names_an_authorizer_its_api_does_not_provide_rolls_back() {
    // The same rule through CreateStack, which is what a client deploying the template calls:
    // the create is accepted, the stack deploys nothing and settles ROLLBACK_COMPLETE carrying
    // the macro's diagnostic — and no api of the document reaches API Gateway. The second row is
    // the control: a document whose event names an authorization every api provides deploys.
    let refused = rows()
        .into_iter()
        .find(|row| row.cause.is_some())
        .expect("the table states a refused document");
    let accepted = rows()
        .into_iter()
        .find(|row| row.cause.is_none() && row.stack == "sam-event-auth-caller-credential")
        .expect("the table states a processed document");
    for row in [refused, accepted] {
        let case = row.case;
        let (router, engine) = router_with_engine();
        let described = deployed(&router, &engine, &row).await;
        let status = xml_text(&described, "StackStatus").unwrap_or_default();
        let reason = xml_text(&described, "StackStatusReason")
            .map(|reason| xml_unescape(&reason))
            .unwrap_or_default();
        match &row.cause {
            Some(cause) => {
                let expected = transform_failure(cause);
                assert_eq!(
                    (status.as_str(), reason.as_str()),
                    ("ROLLBACK_COMPLETE", expected.as_str()),
                    "case {case:?}: expected the stack to roll back carrying {expected:?}, got \
                     ({status:?}, {reason:?}) in {described}"
                );
                let held = held_apis(&router, case).await;
                assert!(
                    held.is_empty(),
                    "case {case:?}: expected a failed transform to create no api, got {held:?}"
                );
                // ...and the stack's OWN events carry that diagnostic: the document the stack
                // would have deployed was never produced, so no resource of it has an event
                // that could report the failure and this is where a client polling the
                // operation reads it.
                let reported: Vec<String> = stack_own_events(&router, case, row.stack)
                    .await
                    .into_iter()
                    .map(|event| xml_unescape(&event.reason))
                    .filter(|reason| reason == &expected)
                    .collect();
                assert!(
                    !reported.is_empty(),
                    "case {case:?}: expected a stack event carrying {expected:?}, got {:?}",
                    stack_own_events(&router, case, row.stack).await
                );
            }
            None => {
                assert_eq!(
                    status, "CREATE_COMPLETE",
                    "case {case:?}: expected the stack to deploy, got ({status:?}, {reason:?}) \
                     in {described}"
                );
                let held = held_apis(&router, case).await;
                assert_eq!(
                    held.len(),
                    1,
                    "case {case:?}: expected the deployed stack's one api, got {held:?}"
                );
            }
        }
    }
}
