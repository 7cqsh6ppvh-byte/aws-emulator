// SPDX-License-Identifier: CC0-1.0

//! The MACRO's own output and the MACRO's own verdict for a WEBSOCKET api declaration: what the
//! processed template holds, what the api API Gateway v2 ends up holding is configured with, and
//! how a document the macro cannot process is reported.
//!
//! RULE: a template whose `Transform` section names the AWS Serverless macro is PROCESSED by that
//! macro before anything reads its resources, so a type the macro defines never reaches
//! CloudFormation's resource-type registry: it is replaced by the native resources it stands for
//! (a WEBSOCKET api, the stage it is deployed to and one route per declared route key), every
//! member the declaration states about the api itself travels to the service that creates it, and
//! a document the macro REFUSES ends in the macro's own aggregate diagnostic — one
//! `Resource with id [<logical id>] is invalid. <fault>` sentence per faulty declaration, counted,
//! with the logical ids taken from the submitted template.
//!
//! The rows differ along what the rule generalises over: how many route keys a declaration states
//! (none, one, several) and whether each names a function, whether it takes the default stage or
//! one of its own, which logical id carries the declaration, which api members it configures, and
//! how many of its declarations are faulty (one, one beside a sound declaration, two).
//!
//! `sam_websocket_api.rs` asserts the deployed estate of such a declaration — the routes, their
//! integrations and the removal with its stack; this suite asserts the macro's OUTPUT DOCUMENT,
//! the api configuration that travels with it and the shape of the refusal's variable parts.

use serde_json::{json, Map, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::apigateway_vpc_link_resources::apigateway;
use crate::change_set_lifecycle::settle_the_store;
use crate::sam_websocket_api::{
    backed_route, capabilities, function, listed_apis, published_id, CONNECT, DEFAULT_ROUTE,
    DEFAULT_STAGE, WEBSOCKET,
};
use crate::stack_lifecycle::{
    call, create_stack, member, router_with_engine, xml_text, xml_unescape,
};
use service_com_amazonaws_cloudformation_cloudformation::state::status;

/// The macro this suite is about, as a `Transform` section names it.
const TRANSFORM: &str = "AWS::Serverless-2016-10-31";

/// The serverless type it expands here, and the native types that expansion stands for.
const WEBSOCKET_DECLARATION: &str = "AWS::Serverless::WebSocketApi";
const NATIVE_API: &str = "AWS::ApiGatewayV2::Api";
const NATIVE_STAGE: &str = "AWS::ApiGatewayV2::Stage";
const NATIVE_ROUTE: &str = "AWS::ApiGatewayV2::Route";
const NATIVE_INTEGRATION: &str = "AWS::ApiGatewayV2::Integration";

/// The namespace the macro's INPUT types live in: no resource of the processed document may
/// carry a type from it, since those types exist only as the macro's input.
const SERVERLESS_NAMESPACE: &str = "AWS::Serverless::";

/// One template: the macro, the function and the declarations the row states, each under its own
/// logical id.
///
/// `sam_websocket_api.rs` writes the one-declaration template of the same shape; this takes a
/// LIST because the refusal rows below carry two declarations, which is what makes the macro's
/// fault count observable.
fn template(declarations: &[(&str, Value)]) -> String {
    let mut resources = Map::new();
    resources.insert("Fn".to_string(), function());
    for (logical_id, properties) in declarations {
        resources.insert(
            (*logical_id).to_string(),
            json!({ "Type": WEBSOCKET_DECLARATION, "Properties": properties.clone() }),
        );
    }
    json!({ "Transform": TRANSFORM, "Resources": Value::Object(resources) }).to_string()
}

/// The `Routes` map of a declaration: every key of `backed` is behind the template's own
/// function ([`backed_route`]), and every key of `unbacked` is stated with an entry that names no
/// function at all.
fn routes(backed: &[&str], unbacked: &[&str]) -> Value {
    let mut declared = Map::new();
    for key in backed {
        declared.insert((*key).to_string(), backed_route());
    }
    for key in unbacked {
        declared.insert((*key).to_string(), json!({}));
    }
    Value::Object(declared)
}

/// One row of the processed-document table: a declaration, and the native resources the macro
/// must have put in its place.
struct Expanded {
    case: &'static str,
    stack: &'static str,
    /// The logical id the declaration is written under, which the expanded api keeps.
    logical_id: &'static str,
    declared: Value,
    /// The `RouteSelectionExpression` the expanded api must carry.
    selection: &'static str,
    /// The stage name the expanded stage must carry.
    stage: &'static str,
    /// How many routes the expansion must plan, and how many integrations behind them.
    route_count: usize,
    integration_count: usize,
}

fn expanded_rows() -> Vec<Expanded> {
    vec![
        Expanded {
            case: "the two reserved route keys, both backed, on the default stage",
            stack: "sam-wsapi-expanded-reserved",
            logical_id: "Sockets",
            declared: json!({
                "Name": "sam-wsapi-expanded-reserved-api",
                "RouteSelectionExpression": "$request.body.action",
                "Routes": routes(&[CONNECT, DEFAULT_ROUTE], &[]),
            }),
            selection: "$request.body.action",
            stage: DEFAULT_STAGE,
            route_count: 2,
            integration_count: 2,
        },
        Expanded {
            case: "a stage of the declaration's own, and a route key with no function behind it \
                   beside a backed one",
            stack: "sam-wsapi-expanded-mixed",
            logical_id: "MessageBus",
            declared: json!({
                "RouteSelectionExpression": "$request.body.type",
                "StageName": "prod",
                "Routes": routes(&[CONNECT], &["ping"]),
            }),
            selection: "$request.body.type",
            stage: "prod",
            route_count: 2,
            integration_count: 1,
        },
        Expanded {
            case: "a declaration that states no routes at all",
            stack: "sam-wsapi-expanded-routeless",
            logical_id: "QuietSockets",
            declared: json!({
                "Name": "sam-wsapi-expanded-routeless-api",
                "RouteSelectionExpression": "$request.body.meta.kind",
            }),
            selection: "$request.body.meta.kind",
            stage: DEFAULT_STAGE,
            route_count: 0,
            integration_count: 0,
        },
    ]
}

#[tokio::test]
async fn the_macro_replaces_a_websocket_declaration_with_the_resources_it_stands_for() {
    for row in expanded_rows() {
        let case = row.case;
        let (router, engine) = router_with_engine();
        let body = template(&[(row.logical_id, row.declared.clone())]);
        let (original, processed) =
            planned_templates(&router, &engine, case, row.stack, &body).await;

        // The macro's INPUT is what the original stage still serves: the expansion replaces the
        // declaration in the processed document, not in the document that was submitted.
        let declared = original
            .get("Resources")
            .and_then(|resources| resources.get(row.logical_id))
            .and_then(|declaration| declaration.get("Type"))
            .and_then(Value::as_str);
        assert_eq!(
            declared,
            Some(WEBSOCKET_DECLARATION),
            "case {case:?}: expected the original stage to serve the declaration as submitted, \
             got {declared:?} ({original})"
        );
        let resources = processed
            .get("Resources")
            .and_then(Value::as_object)
            .unwrap_or_else(|| panic!("case {case:?}: no Resources in {processed}"));

        // No type of the macro's own namespace survives its expansion: that is what keeps the
        // document away from the resource-type registry.
        let surviving: Vec<&str> = resources
            .values()
            .filter_map(|declaration| declaration.get("Type").and_then(Value::as_str))
            .filter(|declared| declared.starts_with(SERVERLESS_NAMESPACE))
            .collect();
        assert!(
            surviving.is_empty(),
            "case {case:?}: expected the macro to expand every serverless type, got \
             {surviving:?} in {processed}"
        );

        // The declaration's own logical id now carries the api it stands for.
        let api = resources
            .get(row.logical_id)
            .unwrap_or_else(|| panic!("case {case:?}: no {} in {processed}", row.logical_id));
        assert_eq!(
            api.get("Type").and_then(Value::as_str),
            Some(NATIVE_API),
            "case {case:?}: expected {} to be a {NATIVE_API}, got {api}",
            row.logical_id
        );
        for (property, expected) in [
            ("ProtocolType", WEBSOCKET),
            ("RouteSelectionExpression", row.selection),
        ] {
            let found = api
                .get("Properties")
                .and_then(|properties| properties.get(property))
                .and_then(Value::as_str);
            assert_eq!(
                found,
                Some(expected),
                "case {case:?}: expected the expanded api's {property} to be {expected:?}, got \
                 {found:?} ({api})"
            );
        }

        // One stage, deployed on the api the declaration became.
        let stages = of_type(resources, NATIVE_STAGE);
        assert_eq!(
            stages.len(),
            1,
            "case {case:?}: expected the expansion to deploy exactly one stage, got {stages:?}"
        );
        let stage = stages[0]
            .get("Properties")
            .unwrap_or_else(|| panic!("case {case:?}: no stage properties in {processed}"));
        let found = stage.get("StageName").and_then(Value::as_str);
        assert_eq!(
            found,
            Some(row.stage),
            "case {case:?}: expected the expanded stage to be {:?}, got {found:?} ({stage})",
            row.stage
        );
        assert_eq!(
            stage.get("ApiId"),
            Some(&json!({ "Ref": row.logical_id })),
            "case {case:?}: expected the stage to be deployed on the expanded api, got {stage}"
        );

        // One route per declared route key, and one integration per key that named a function.
        for (native, expected) in [
            (NATIVE_ROUTE, row.route_count),
            (NATIVE_INTEGRATION, row.integration_count),
        ] {
            let planned = of_type(resources, native);
            assert_eq!(
                planned.len(),
                expected,
                "case {case:?}: expected {expected} {native} resources, got {}: {planned:?}",
                planned.len()
            );
        }
    }
}

/// One row of the configured-api table: what the declaration states about the api ITSELF, and
/// what API Gateway v2 must report for the api the stack created.
struct Configured {
    case: &'static str,
    stack: &'static str,
    logical_id: &'static str,
    declared: Value,
    /// The members `GetApi` must report, as that operation spells them — a `null` expectation
    /// is a member the declaration stated nothing for, which nothing may invent a value for.
    expected: Vec<(&'static str, Value)>,
    /// The tags the api must carry, beside whatever CloudFormation tags its own resources with.
    tags: Vec<(&'static str, &'static str)>,
}

fn configured_rows() -> Vec<Configured> {
    vec![
        Configured {
            case: "every api member the declaration can configure",
            stack: "sam-wsapi-configured-full",
            logical_id: "ChatSockets",
            declared: json!({
                "Name": "sam-wsapi-configured-full-api",
                "Description": "the chat fan-out socket",
                "Version": "2026-01-02",
                "RouteSelectionExpression": "$request.body.action",
                "ApiKeySelectionExpression": "$context.authorizer.usageIdentifierKey",
                "DisableExecuteApiEndpoint": true,
                "Tags": { "team": "realtime", "tier": "edge" },
                "Routes": routes(&[CONNECT, DEFAULT_ROUTE], &[]),
            }),
            expected: vec![
                ("name", json!("sam-wsapi-configured-full-api")),
                ("protocolType", json!(WEBSOCKET)),
                ("description", json!("the chat fan-out socket")),
                ("version", json!("2026-01-02")),
                ("routeSelectionExpression", json!("$request.body.action")),
                (
                    "apiKeySelectionExpression",
                    json!("$context.authorizer.usageIdentifierKey"),
                ),
                ("disableExecuteApiEndpoint", json!(true)),
            ],
            tags: vec![("team", "realtime"), ("tier", "edge")],
        },
        Configured {
            case: "a declaration that configures nothing beyond what the api requires",
            stack: "sam-wsapi-configured-bare",
            logical_id: "TelemetrySockets",
            declared: json!({
                "RouteSelectionExpression": "$request.body.meta.kind",
                "DisableExecuteApiEndpoint": false,
                "Routes": routes(&["sendMessage"], &[]),
            }),
            expected: vec![
                // A declaration that names no api is named by its own logical id.
                ("name", json!("TelemetrySockets")),
                ("protocolType", json!(WEBSOCKET)),
                ("routeSelectionExpression", json!("$request.body.meta.kind")),
                ("disableExecuteApiEndpoint", json!(false)),
                ("description", Value::Null),
                ("version", Value::Null),
            ],
            tags: vec![],
        },
    ]
}

#[tokio::test]
async fn what_the_declaration_configures_is_what_api_gateway_holds() {
    for row in configured_rows() {
        let case = row.case;
        let (router, engine) = router_with_engine();
        let (code, body) = create_stack(
            &router,
            row.stack,
            &template(&[(row.logical_id, row.declared.clone())]),
            &capabilities(),
        )
        .await;
        assert_eq!(
            code, 200,
            "case {case:?}: expected CreateStack to be accepted, got {code} {body}"
        );
        settle_the_store(&router, &engine).await;
        let (code, described) =
            call(&router, "DescribeStacks", &[member("StackName", row.stack)]).await;
        assert_eq!(
            code, 200,
            "case {case:?}: expected DescribeStacks to answer, got {code} {described}"
        );
        assert_eq!(
            xml_text(&described, "StackStatus").as_deref(),
            Some(status::CREATE_COMPLETE),
            "case {case:?}: expected the stack to deploy the expanded api, got {described}"
        );

        let api_id = published_id(&router, case, row.stack, row.logical_id).await;
        let (code, api) = apigateway(&router, "GET", &format!("/v2/apis/{api_id}")).await;
        assert_eq!(
            code, 200,
            "case {case:?}: expected GetApi({api_id}) to answer 200, got {code} with {api}"
        );
        for (name, expected) in &row.expected {
            let found = api.get(*name).filter(|value| !value.is_null());
            if expected.is_null() {
                assert!(
                    found.is_none(),
                    "case {case:?}: expected the api to carry no {name}, got {found:?} ({api})"
                );
                continue;
            }
            assert_eq!(
                found,
                Some(expected),
                "case {case:?}: expected the api's {name} to be {expected}, got {found:?} ({api})"
            );
        }
        for (key, value) in &row.tags {
            let found = api
                .get("tags")
                .and_then(|tags| tags.get(*key))
                .and_then(Value::as_str);
            assert_eq!(
                found,
                Some(*value),
                "case {case:?}: expected the api to carry the declared tag {key}={value:?}, got \
                 {found:?} ({api})"
            );
        }
    }
}

/// One row of the refusal table: the declarations a document carries and the faults the macro
/// must report, by the logical id of each declaration that is faulty.
struct Refused {
    case: &'static str,
    stack: &'static str,
    declarations: Vec<(&'static str, Value)>,
    faulty: Vec<&'static str>,
}

/// A declaration the macro CAN expand, for a row that pairs a sound declaration with a faulty
/// one.
fn sound() -> Value {
    json!({
        "RouteSelectionExpression": "$request.body.action",
        "Routes": routes(&[CONNECT], &[]),
    })
}

/// A declaration the macro cannot expand: it states none of the property the api it becomes
/// cannot be created without.
fn missing_selection() -> Value {
    json!({ "Routes": routes(&[CONNECT], &[]) })
}

fn refused_rows() -> Vec<Refused> {
    vec![
        Refused {
            case: "one faulty declaration, under a logical id of the template's own",
            stack: "sam-wsapi-refused-one",
            declarations: vec![("SocketBus", missing_selection())],
            faulty: vec!["SocketBus"],
        },
        Refused {
            case: "a faulty declaration beside one the macro can expand",
            stack: "sam-wsapi-refused-beside",
            declarations: vec![("GoodSockets", sound()), ("BadSockets", missing_selection())],
            faulty: vec!["BadSockets"],
        },
        Refused {
            case: "two faulty declarations, which the macro counts",
            stack: "sam-wsapi-refused-two",
            declarations: vec![
                ("Alpha", missing_selection()),
                ("Bravo", missing_selection()),
            ],
            faulty: vec!["Alpha", "Bravo"],
        },
    ]
}

#[tokio::test]
async fn the_macro_counts_the_faulty_declarations_and_names_each_by_its_logical_id() {
    for row in refused_rows() {
        let case = row.case;
        let (router, engine) = router_with_engine();
        let mut members = vec![
            member("StackName", row.stack),
            member("ChangeSetName", "plan"),
            member("ChangeSetType", "CREATE"),
            member("TemplateBody", &template(&row.declarations)),
        ];
        members.extend(capabilities());
        let (code, body) = call(&router, "CreateChangeSet", &members).await;
        assert_eq!(
            code, 200,
            "case {case:?}: expected CreateChangeSet to be accepted, got {code} {body}"
        );
        settle_the_store(&router, &engine).await;
        let (code, described) = call(
            &router,
            "DescribeChangeSet",
            &[
                member("ChangeSetName", "plan"),
                member("StackName", row.stack),
            ],
        )
        .await;
        assert_eq!(
            code, 200,
            "case {case:?}: expected the change set to be describable, got {code} {described}"
        );
        let found = xml_text(&described, "Status").unwrap_or_default();
        assert_eq!(
            found, "FAILED",
            "case {case:?}: expected the macro's failure to fail the change set, got {found:?} \
             ({described})"
        );
        let reason = xml_text(&described, "StatusReason").unwrap_or_default();
        let prefix = format!(
            "Transform {TRANSFORM} failed with: Invalid Serverless Application Specification \
             document. Number of errors found: {}. ",
            row.faulty.len()
        );
        assert!(
            reason.starts_with(&prefix),
            "case {case:?}: expected the reason to open with {prefix:?}, got {reason:?}"
        );
        for logical_id in &row.faulty {
            let sentence = format!(
                "Resource with id [{logical_id}] is invalid. Missing required property \
                 'RouteSelectionExpression'."
            );
            assert!(
                reason.contains(&sentence),
                "case {case:?}: expected the reason to carry {sentence:?}, got {reason:?}"
            );
        }
        // A sound declaration is reported about by nothing: only the faulty ones are named.
        for (logical_id, _) in row
            .declarations
            .iter()
            .filter(|(logical_id, _)| !row.faulty.contains(logical_id))
        {
            assert!(
                !reason.contains(&format!("[{logical_id}]")),
                "case {case:?}: expected the reason to name only the faulty declarations, got \
                 {reason:?}"
            );
        }
        // A refused document plans nothing, so no api reached API Gateway v2.
        let items = listed_apis(&router, case).await;
        assert!(
            items.is_empty(),
            "case {case:?}: expected a refused document to create no api, got {items:?}"
        );
    }
}

/// The resources of a processed document that carry one native type.
fn of_type<'a>(resources: &'a Map<String, Value>, native: &str) -> Vec<&'a Value> {
    resources
        .values()
        .filter(|declaration| declaration.get("Type").and_then(Value::as_str) == Some(native))
        .collect()
}

/// The templates a `CREATE` change set over `body` plans, as JSON documents: the document as
/// SUBMITTED (`TemplateStage=Original`) and the macro's own output
/// (`TemplateStage=Processed`), which is what CloudFormation plans and deploys.
async fn planned_templates(
    router: &MultiServiceRouter,
    engine: &std::sync::Arc<engine::InMemoryEngine>,
    case: &str,
    stack: &str,
    body: &str,
) -> (Value, Value) {
    let mut members = vec![
        member("StackName", stack),
        member("ChangeSetName", "plan"),
        member("ChangeSetType", "CREATE"),
        member("TemplateBody", body),
    ];
    members.extend(capabilities());
    let (code, answer) = call(router, "CreateChangeSet", &members).await;
    assert_eq!(
        code, 200,
        "case {case:?}: expected CreateChangeSet to be accepted, got {code} {answer}"
    );
    settle_the_store(router, engine).await;
    (
        planned_template(router, case, stack, "Original").await,
        planned_template(router, case, stack, "Processed").await,
    )
}

/// The template one planned change set serves at one `TemplateStage`, as a JSON document.
async fn planned_template(
    router: &MultiServiceRouter,
    case: &str,
    stack: &str,
    stage: &str,
) -> Value {
    let (code, answer) = call(
        router,
        "GetTemplate",
        &[
            member("StackName", stack),
            member("ChangeSetName", "plan"),
            member("TemplateStage", stage),
        ],
    )
    .await;
    assert_eq!(
        code, 200,
        "case {case:?}: expected the {stage} template to be readable, got {code} {answer}"
    );
    let served = xml_text(&answer, "TemplateBody")
        .map(|body| xml_unescape(&body))
        .unwrap_or_else(|| panic!("case {case:?}: no TemplateBody in {answer}"));
    serde_json::from_str(&served)
        .unwrap_or_else(|error| panic!("case {case:?}: expected a JSON document, got {error}"))
}
