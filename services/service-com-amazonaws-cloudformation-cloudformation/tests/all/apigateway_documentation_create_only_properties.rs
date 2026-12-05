// SPDX-License-Identifier: CC0-1.0

//! The properties of the `AWS::ApiGateway::*` records INSIDE a REST API that are FIXED when API
//! Gateway creates them — the two documentation types and the customization of one of the
//! responses the api itself returns — end to end: the CloudFormation calls over its awsQuery
//! wire, the records over Amazon API Gateway's own `restJson1` wire.
//!
//! RULE under test: **a property whose value the owning service fixes when it creates the
//! resource — one no update call of that service takes a new value for — is create-only: a
//! revision that states it differently asks for a DIFFERENT resource, so CloudFormation plans
//! the change as a `Modify` with `Replacement` `True` and the property's own
//! `RequiresRecreation` `Always`, and the deployment CARRIES IT OUT as a replacement (the new
//! resource is created, the old one is deleted and the stack reaches `UPDATE_COMPLETE`) rather
//! than failing the resource and rolling the update back.**
//!
//! Which properties those are is read off the calls API Gateway publishes for each type: a
//! documentation PART documents one entity of one api — `restApiId` is an `@httpLabel` of every
//! call on a part and the entity is `CreateDocumentationPart`'s `@required` `location`, while
//! `UpdateDocumentationPart` takes only the `patchOperations` that write the part's own
//! `properties` — a documentation VERSION is a snapshot of one api, addressed by `restApiId` the
//! same way, with `UpdateDocumentationVersion`'s patch surface being the snapshot's description,
//! and a GATEWAY RESPONSE is the customization of one response TYPE of one api, which are the
//! two `@httpLabel`s of every call on one while its status code, parameters and templates travel
//! in the put's body
//! (`smithy_query(query="operation",operation="CreateDocumentationPart,UpdateDocumentationPart,\
//! UpdateDocumentationVersion,PutGatewayResponse")`). So none of the three can be moved, and a
//! revision that moves one asks for a resource the one that exists cannot become.
//!
//! Why it matters: the change set is the contract a client reviews before executing, and a plan
//! that calls a create-only change an in-place modify lets a replacement-blocking review gate
//! pass a change that must recreate the resource. And a deployment that FAILS such a change
//! leaves the stack rolled back and needing manual recovery, so a client that documents a
//! resource path after documenting the api cannot deploy that change at all.
//!
//! The rows differ along what the rule generalises over: WHICH type the revision restates
//! (a part, a snapshot, a response customization), WHICH create-only property it restates (the
//! entity a part documents, the api each record lives in, the label a snapshot is keyed by, the
//! response type a customization is for) and — the other side of the rule — a property the
//! owning service's own call DOES write, which recreates nothing.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::apigateway_vpc_link_resources::apigateway;
use crate::change_set_lifecycle::settle_the_store;
use crate::harness::{settled_stack, settled_stack_status, stack_event_reasons, REGION};
use crate::stack_lifecycle::{
    call, create_stack, member, output_value, router, router_with_engine, xml_blocks, xml_text,
};
use service_com_amazonaws_cloudformation_cloudformation::state::change_action;
use service_com_amazonaws_cloudformation_cloudformation::state::change_plan::{
    replacement, requires_recreation,
};
use service_com_amazonaws_cloudformation_cloudformation::state::status;

/// The logical ids every revision below declares: two apis, the part that documents one of
/// them, the snapshot of one api's documentation and the customization of one of the responses
/// one api itself returns.
const ORIGIN: &str = "Origin";
const TARGET: &str = "Target";
const PART: &str = "Part";
const SNAPSHOT: &str = "Snapshot";
const RESPONSE: &str = "Response";

/// The resource types those five declare.
const REST_API: &str = "AWS::ApiGateway::RestApi";
const DOCUMENTATION_PART: &str = "AWS::ApiGateway::DocumentationPart";
const DOCUMENTATION_VERSION: &str = "AWS::ApiGateway::DocumentationVersion";
const GATEWAY_RESPONSE: &str = "AWS::ApiGateway::GatewayResponse";

/// The property names those types publish, which is what a `RequiresRecreation` detail is
/// reported under.
const LOCATION: &str = "Location";
const REST_API_ID: &str = "RestApiId";
const DOCUMENTATION_VERSION_PROPERTY: &str = "DocumentationVersion";
const DESCRIPTION: &str = "Description";
const RESPONSE_TYPE: &str = "ResponseType";
const STATUS_CODE: &str = "StatusCode";

/// The message API Gateway answers for a documentation part its api no longer holds, and the
/// one it answers for a snapshot an api does not hold — each that service's own sentence.
const NO_SUCH_PART: &str = "Invalid Documentation part identifier specified";
const NO_SUCH_VERSION: &str = "Invalid Documentation version specified";

/// One revision of the stack this suite deploys. Every field is a value a row restates.
#[derive(Clone, Copy, Debug)]
struct Shape {
    /// The ORIGIN api's `Description` — a property `UpdateRestApi` writes, which recreates
    /// nothing.
    origin_description: &'static str,
    /// Which api the part documents, by logical id.
    part_api: &'static str,
    /// The `Type` of the entity the part documents, a value of
    /// `DocumentationPartLocation$type`.
    part_location_type: &'static str,
    /// That location's `Path`, which the entity types that take one carry.
    part_location_path: Option<&'static str>,
    /// The part's documentation content, which `UpdateDocumentationPart` writes.
    part_content: &'static str,
    /// Which api the snapshot is of, by logical id.
    version_api: &'static str,
    /// The label the snapshot is keyed by, which is the name the naming rules read off this
    /// declaration.
    version_label: &'static str,
    /// The snapshot's description, which `UpdateDocumentationVersion` writes.
    version_description: &'static str,
    /// Which of the responses the api itself returns the customization is for, a value of
    /// `GatewayResponse$responseType`.
    response_type: &'static str,
    /// The status code that customized response answers with, which the put writes.
    response_status: &'static str,
}

/// The revision every row is deployed from, and the one each row restates ONE value of.
const CREATED: Shape = Shape {
    origin_description: "the api as created",
    part_api: ORIGIN,
    part_location_type: "API",
    part_location_path: None,
    part_content: r#"{"description":"the api as documented"}"#,
    version_api: ORIGIN,
    version_label: "v1",
    version_description: "the first snapshot",
    response_type: "DEFAULT_4XX",
    response_status: "404",
};

/// The `Location` a revision declares for the part: the entity type, and the path for a type
/// that takes one.
fn declared_location(shape: &Shape) -> Value {
    let mut location = serde_json::Map::new();
    location.insert("Type".to_string(), json!(shape.part_location_type));
    if let Some(path) = shape.part_location_path {
        location.insert("Path".to_string(), json!(path));
    }
    Value::Object(location)
}

/// One api declaration, named after the stack that deploys it.
fn api(stack: &str, suffix: &str, description: Option<&str>) -> Value {
    let mut properties = serde_json::Map::new();
    properties.insert("Name".to_string(), json!(format!("{stack}-{suffix}")));
    properties.insert(
        "EndpointConfiguration".to_string(),
        json!({ "Types": ["REGIONAL"] }),
    );
    if let Some(description) = description {
        properties.insert(DESCRIPTION.to_string(), json!(description));
    }
    json!({ "Type": REST_API, "Properties": Value::Object(properties) })
}

/// The template one revision deploys: the two apis, the part, the snapshot and the response
/// customization, with the identifiers each is published under as the stack's outputs.
fn template(stack: &str, shape: &Shape) -> String {
    let mut resources = serde_json::Map::new();
    resources.insert(
        ORIGIN.to_string(),
        api(stack, "origin", Some(shape.origin_description)),
    );
    resources.insert(TARGET.to_string(), api(stack, "target", None));
    resources.insert(
        PART.to_string(),
        json!({
            "Type": DOCUMENTATION_PART,
            "Properties": {
                "RestApiId": { "Ref": shape.part_api },
                "Location": declared_location(shape),
                "Properties": shape.part_content
            }
        }),
    );
    resources.insert(
        SNAPSHOT.to_string(),
        json!({
            "Type": DOCUMENTATION_VERSION,
            "Properties": {
                "RestApiId": { "Ref": shape.version_api },
                "DocumentationVersion": shape.version_label,
                "Description": shape.version_description
            }
        }),
    );
    resources.insert(
        RESPONSE.to_string(),
        json!({
            "Type": GATEWAY_RESPONSE,
            "Properties": {
                "RestApiId": { "Ref": ORIGIN },
                "ResponseType": shape.response_type,
                "StatusCode": shape.response_status
            }
        }),
    );
    let mut outputs = serde_json::Map::new();
    for logical_id in PUBLISHED {
        outputs.insert(
            format!("{logical_id}Id"),
            json!({ "Value": { "Ref": logical_id } }),
        );
    }
    json!({
        "Resources": Value::Object(resources),
        "Outputs": Value::Object(outputs)
    })
    .to_string()
}

/// The logical resources whose published identifier every case reads.
const PUBLISHED: [&str; 5] = [ORIGIN, TARGET, PART, SNAPSHOT, RESPONSE];

/// The identifier the stack publishes for each of those, read off the settled stack's own
/// outputs.
fn published(described: &str) -> Vec<(&'static str, String)> {
    PUBLISHED
        .iter()
        .map(|logical_id| {
            (
                *logical_id,
                output_value(described, &format!("{logical_id}Id")).unwrap_or_default(),
            )
        })
        .collect()
}

/// One of those identifiers.
fn id_of(ids: &[(&'static str, String)], logical_id: &str) -> String {
    ids.iter()
        .find(|(held, _)| *held == logical_id)
        .map(|(_, id)| id.clone())
        .unwrap_or_else(|| panic!("the stack publishes an id for {logical_id}"))
}

/// Deploy the first revision and answer what it published, asserting the stack completed.
async fn created(router: &MultiServiceRouter, case: &str, stack: &str) -> Vec<(&'static str, String)> {
    let (code, body) = create_stack(router, stack, &template(stack, &CREATED), &[]).await;
    assert_eq!(
        code, 200,
        "case {case:?}: CreateStack must answer 200, got {code} {body}"
    );
    let described = settled_stack(case, router, REGION, stack).await;
    assert!(
        described.contains(status::CREATE_COMPLETE),
        "case {case:?}: expected the first revision to deploy, got {described}"
    );
    let ids = published(&described);
    for (logical_id, id) in &ids {
        assert!(
            !id.is_empty(),
            "case {case:?}: expected the stack to publish an id for {logical_id}, got \
             {described}"
        );
    }
    ids
}

// ---------------------------------------------------------------------------
// What a change set PLANS for a create-only change
// ---------------------------------------------------------------------------

/// One row of the plan table: the revision the change set is for, and what it must say about
/// the one resource that revision changes.
struct PlanRow {
    case: &'static str,
    stack: &'static str,
    revised: Shape,
    logical_resource_id: &'static str,
    replacement: &'static str,
    /// The `(Target.Name, Target.RequiresRecreation)` pairs the plan's `Details` must carry.
    details: &'static [(&'static str, &'static str)],
}

fn plan_rows() -> Vec<PlanRow> {
    vec![
        PlanRow {
            case: "a snapshot pointed at another api",
            stack: "apigw-doc-plan-version-api",
            revised: Shape {
                version_api: TARGET,
                ..CREATED
            },
            logical_resource_id: SNAPSHOT,
            replacement: replacement::TRUE,
            details: &[(REST_API_ID, requires_recreation::ALWAYS)],
        },
        PlanRow {
            case: "a snapshot keyed by another label",
            stack: "apigw-doc-plan-version-label",
            revised: Shape {
                version_label: "v2",
                ..CREATED
            },
            logical_resource_id: SNAPSHOT,
            replacement: replacement::TRUE,
            details: &[(
                DOCUMENTATION_VERSION_PROPERTY,
                requires_recreation::ALWAYS,
            )],
        },
        PlanRow {
            case: "a part moved to another entity of the same api",
            stack: "apigw-doc-plan-part-location",
            revised: Shape {
                part_location_type: "RESOURCE",
                part_location_path: Some("/"),
                ..CREATED
            },
            logical_resource_id: PART,
            replacement: replacement::TRUE,
            details: &[(LOCATION, requires_recreation::ALWAYS)],
        },
        PlanRow {
            case: "a part moved to another api",
            stack: "apigw-doc-plan-part-api",
            revised: Shape {
                part_api: TARGET,
                ..CREATED
            },
            logical_resource_id: PART,
            replacement: replacement::TRUE,
            details: &[(REST_API_ID, requires_recreation::ALWAYS)],
        },
        PlanRow {
            case: "a customization moved to another response type of the same api",
            stack: "apigw-doc-plan-response-type",
            revised: Shape {
                response_type: "DEFAULT_5XX",
                ..CREATED
            },
            logical_resource_id: RESPONSE,
            replacement: replacement::TRUE,
            details: &[(RESPONSE_TYPE, requires_recreation::ALWAYS)],
        },
        // The other side of the rule: a property the owning service's own call WRITES
        // recreates nothing, so the plan promises an in-place modify.
        PlanRow {
            case: "the status code a customized response answers with, which the put writes",
            stack: "apigw-doc-plan-response-status",
            revised: Shape {
                response_status: "410",
                ..CREATED
            },
            logical_resource_id: RESPONSE,
            replacement: replacement::FALSE,
            details: &[(STATUS_CODE, requires_recreation::NEVER)],
        },
        PlanRow {
            case: "an api's description, which its own patch call writes",
            stack: "apigw-doc-plan-api-description",
            revised: Shape {
                origin_description: "the api as revised",
                ..CREATED
            },
            logical_resource_id: ORIGIN,
            replacement: replacement::FALSE,
            details: &[(DESCRIPTION, requires_recreation::NEVER)],
        },
    ]
}

/// One `ResourceChange` a `DescribeChangeSet` response carries, as the plan reports it.
#[derive(Debug, PartialEq, Eq)]
struct PlannedChange {
    logical_resource_id: String,
    action: String,
    replacement: String,
    /// The `(Target.Name, Target.RequiresRecreation)` pairs of its `Details`.
    details: Vec<(String, String)>,
}

/// Every `ResourceChange` the response carries, in response order.
fn planned_changes(xml: &str) -> Vec<PlannedChange> {
    xml_blocks(xml, "ResourceChange")
        .iter()
        .map(|change| PlannedChange {
            logical_resource_id: xml_text(change, "LogicalResourceId").unwrap_or_default(),
            action: xml_text(change, "Action").unwrap_or_default(),
            replacement: xml_text(change, "Replacement").unwrap_or_default(),
            details: xml_blocks(change, "Details")
                .first()
                .map(|details| {
                    xml_blocks(details, "member")
                        .iter()
                        .map(|entry| {
                            (
                                xml_text(entry, "Name").unwrap_or_default(),
                                xml_text(entry, "RequiresRecreation").unwrap_or_default(),
                            )
                        })
                        .collect()
                })
                .unwrap_or_default(),
        })
        .collect()
}

#[tokio::test]
async fn a_change_set_plans_a_create_only_api_gateway_change_as_a_replacement() {
    let (router, engine) = router_with_engine();
    for row in plan_rows() {
        let case = row.case;
        created(&router, case, row.stack).await;

        let (code, body) = call(
            &router,
            "CreateChangeSet",
            &[
                member("StackName", row.stack),
                member("ChangeSetName", "documentation"),
                member("TemplateBody", &template(row.stack, &row.revised)),
            ],
        )
        .await;
        assert_eq!(
            code, 200,
            "case {case:?}: CreateChangeSet must answer 200, got {code} {body}"
        );
        settle_the_store(&router, &engine).await;

        let (code, body) = call(
            &router,
            "DescribeChangeSet",
            &[
                member("ChangeSetName", "documentation"),
                member("StackName", row.stack),
            ],
        )
        .await;
        assert_eq!(
            code, 200,
            "case {case:?}: DescribeChangeSet must answer 200, got {code} {body}"
        );

        let planned = planned_changes(&body);
        let expected = PlannedChange {
            logical_resource_id: row.logical_resource_id.to_string(),
            action: change_action::MODIFY.to_string(),
            replacement: row.replacement.to_string(),
            details: row
                .details
                .iter()
                .map(|(name, recreation)| ((*name).to_string(), (*recreation).to_string()))
                .collect(),
        };
        assert_eq!(
            planned.len(),
            1,
            "case {case:?}: expected the one edit to plan one change, got {planned:?}"
        );
        assert_eq!(
            planned[0], expected,
            "case {case:?}: expected the plan to report {expected:?}, got {:?}",
            planned[0]
        );
    }
}

// ---------------------------------------------------------------------------
// What the DEPLOYMENT does with one
// ---------------------------------------------------------------------------

/// Which create-only property the update restates, which is what decides where the resource it
/// replaces was and where the replacement is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Moved {
    /// The part's `Location`: the entity of the api it documents.
    PartLocation,
    /// The part's `RestApiId`: the api that holds it.
    PartApi,
    /// The snapshot's `RestApiId`: the api it is a snapshot of.
    VersionApi,
    /// The customization's `ResponseType`: which of the api's own responses it customizes.
    ResponseType,
}

/// One row of the update table.
struct UpdateRow {
    case: &'static str,
    stack: &'static str,
    moved: Moved,
    revised: Shape,
}

fn update_rows() -> Vec<UpdateRow> {
    vec![
        UpdateRow {
            case: "a part moved from the api itself to a resource of it",
            stack: "apigw-doc-move-part-location",
            moved: Moved::PartLocation,
            revised: Shape {
                part_location_type: "RESOURCE",
                part_location_path: Some("/"),
                ..CREATED
            },
        },
        UpdateRow {
            case: "a part moved to another api",
            stack: "apigw-doc-move-part-api",
            moved: Moved::PartApi,
            revised: Shape {
                part_api: TARGET,
                ..CREATED
            },
        },
        UpdateRow {
            case: "a snapshot pointed at another api",
            stack: "apigw-doc-move-version-api",
            moved: Moved::VersionApi,
            revised: Shape {
                version_api: TARGET,
                ..CREATED
            },
        },
        UpdateRow {
            case: "a customization moved to another of the api's own responses",
            stack: "apigw-doc-move-response-type",
            moved: Moved::ResponseType,
            revised: Shape {
                response_type: "DEFAULT_5XX",
                ..CREATED
            },
        },
    ]
}

/// One API Gateway read, answered with its HTTP status and its document.
async fn read(router: &MultiServiceRouter, uri: &str) -> (u16, Value) {
    apigateway(router, "GET", uri).await
}

/// The STORED parts of one api, narrowed to one entity type where the caller names one —
/// the collection `GetDocumentationParts` answers, whose `item` member a page holding none
/// carries not at all.
///
/// That collection also reports a location-only row for every documentable entity of the
/// api nothing documents yet; such a row carries no `id`, because `DocumentationPart$id` is
/// "generated by API Gateway when the `DocumentationPart` is created" and none was, so the
/// rows this helper answers with are the parts a caller (here: a stack) actually wrote.
async fn listed_parts(
    router: &MultiServiceRouter,
    case: &str,
    api_id: &str,
    entity_type: Option<&str>,
) -> Vec<Value> {
    let uri = match entity_type {
        Some(entity_type) => {
            format!("/restapis/{api_id}/documentation/parts?type={entity_type}")
        }
        None => format!("/restapis/{api_id}/documentation/parts"),
    };
    let (code, page) = read(router, &uri).await;
    assert_eq!(
        code, 200,
        "case {case:?}: GetDocumentationParts must answer 200, got {code} {page}"
    );
    page.get("item")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter(|item| item.get("id").and_then(Value::as_str).is_some())
                .cloned()
                .collect()
        })
        .unwrap_or_default()
}

/// Hold one API Gateway read to the refusal that service answers for a record it does not
/// hold: the modelled 404, carrying that service's own sentence.
async fn refused_as_absent(router: &MultiServiceRouter, case: &str, uri: &str, sentence: &str) {
    let (code, refused) = read(router, uri).await;
    assert_eq!(
        code, 404,
        "case {case:?}: expected {uri} to be refused as absent, got {code} {refused}"
    );
    assert_eq!(
        refused["message"],
        json!(sentence),
        "case {case:?}: expected the refusal {sentence:?}, got {refused}"
    );
}

#[tokio::test]
async fn an_update_that_moves_an_api_gateway_record_replaces_it_and_completes() {
    for row in update_rows() {
        let case = row.case;
        let router = router();
        let before = created(&router, case, row.stack).await;

        let (code, body) = call(
            &router,
            "UpdateStack",
            &[
                member("StackName", row.stack),
                member("TemplateBody", &template(row.stack, &row.revised)),
            ],
        )
        .await;
        assert_eq!(
            code, 200,
            "case {case:?}: UpdateStack must answer 200, got {code} {body}"
        );
        let settled = settled_stack_status(case, &router, REGION, row.stack).await;
        if settled != status::UPDATE_COMPLETE {
            // What the stack recorded is the diagnosis a client would read, so a case that
            // did not complete says WHY rather than only what status it settled on.
            let recorded = stack_event_reasons(&router, REGION, row.stack).await;
            panic!(
                "case {case:?}: expected the update to complete, got {settled:?}; the stack \
                 recorded {recorded:?}"
            );
        }

        let described = settled_stack(case, &router, REGION, row.stack).await;
        let after = published(&described);
        // The ONE resource the revision restated is the one that gets a new physical resource:
        // every other logical resource of the stack — both apis among them — keeps the
        // identifier it was created under.
        let replaced_resource = match row.moved {
            Moved::PartLocation | Moved::PartApi => PART,
            Moved::VersionApi => SNAPSHOT,
            Moved::ResponseType => RESPONSE,
        };
        for logical_id in PUBLISHED.iter().filter(|held| **held != replaced_resource) {
            assert_eq!(
                id_of(&after, logical_id),
                id_of(&before, logical_id),
                "case {case:?}: expected {logical_id} to keep its identifier, got {described}"
            );
        }
        assert_ne!(
            id_of(&after, replaced_resource),
            id_of(&before, replaced_resource),
            "case {case:?}: expected {replaced_resource} to be published under a new \
             identifier, got {described}"
        );
        let origin = id_of(&after, ORIGIN);
        let target = id_of(&after, TARGET);

        match row.moved {
            Moved::PartLocation | Moved::PartApi => {
                let replaced = id_of(&before, PART);
                let published_now = id_of(&after, PART);
                // The part the revision replaced is gone from the api that held it.
                refused_as_absent(
                    &router,
                    case,
                    &format!("/restapis/{origin}/documentation/parts/{replaced}"),
                    NO_SUCH_PART,
                )
                .await;
                // ...and the replacement documents what the revision declared, where it
                // declared it.
                let holding = if row.moved == Moved::PartApi {
                    &target
                } else {
                    &origin
                };
                let (code, part) = read(
                    &router,
                    &format!("/restapis/{holding}/documentation/parts/{published_now}"),
                )
                .await;
                assert_eq!(
                    code, 200,
                    "case {case:?}: expected API Gateway to hold the replacement, got {code} \
                     {part}"
                );
                assert_eq!(
                    part["location"]["type"],
                    json!(row.revised.part_location_type),
                    "case {case:?}: expected the declared entity type in force, got {part}"
                );
                assert_eq!(
                    part["properties"],
                    json!(row.revised.part_content),
                    "case {case:?}: expected the declared content in force, got {part}"
                );
                // Nothing is left documenting what the part was moved OFF.
                let left = match row.moved {
                    Moved::PartLocation => {
                        listed_parts(&router, case, &origin, Some(CREATED.part_location_type))
                            .await
                    }
                    _ => listed_parts(&router, case, &origin, None).await,
                };
                assert!(
                    left.is_empty(),
                    "case {case:?}: expected nothing left where the part was, got {left:?}"
                );
            }
            Moved::VersionApi => {
                let label = row.revised.version_label;
                // A snapshot is keyed by its label inside the api that holds it, which is the
                // pair this type's `Ref` resolves to.
                assert_eq!(
                    id_of(&before, SNAPSHOT),
                    format!("{label}|{origin}"),
                    "case {case:?}: expected the snapshot to have been published under the \
                     first api, got {before:?}"
                );
                assert_eq!(
                    id_of(&after, SNAPSHOT),
                    format!("{label}|{target}"),
                    "case {case:?}: expected the snapshot to move to the other api, got \
                     {described}"
                );
                refused_as_absent(
                    &router,
                    case,
                    &format!("/restapis/{origin}/documentation/versions/{label}"),
                    NO_SUCH_VERSION,
                )
                .await;
                let (code, snapshot) = read(
                    &router,
                    &format!("/restapis/{target}/documentation/versions/{label}"),
                )
                .await;
                assert_eq!(
                    code, 200,
                    "case {case:?}: expected API Gateway to hold the moved snapshot, got {code} \
                     {snapshot}"
                );
                assert_eq!(
                    snapshot["version"],
                    json!(label),
                    "case {case:?}: expected the declared label in force, got {snapshot}"
                );
                assert_eq!(
                    snapshot["description"],
                    json!(row.revised.version_description),
                    "case {case:?}: expected the declared description in force, got {snapshot}"
                );
            }
            Moved::ResponseType => {
                let moved_to = row.revised.response_type;
                // A customization is addressed by the api and the response type it is for,
                // which is the pair this type's `Ref` resolves to.
                assert_eq!(
                    id_of(&before, RESPONSE),
                    format!("{origin}:{}", CREATED.response_type),
                    "case {case:?}: expected the customization to have been published for the \
                     first response type, got {before:?}"
                );
                assert_eq!(
                    id_of(&after, RESPONSE),
                    format!("{origin}:{moved_to}"),
                    "case {case:?}: expected the customization to move to the other response \
                     type, got {described}"
                );
                // The response type the customization was taken off answers the response API
                // Gateway GENERATES for it again, which that service reports as its own
                // (`defaultResponse: true`) rather than as a customization of the stack's.
                let (code, generated) = read(
                    &router,
                    &format!(
                        "/restapis/{origin}/gatewayresponses/{}",
                        CREATED.response_type
                    ),
                )
                .await;
                assert_eq!(
                    code, 200,
                    "case {case:?}: expected API Gateway to report the response type, got \
                     {code} {generated}"
                );
                assert_eq!(
                    generated["defaultResponse"],
                    json!(true),
                    "case {case:?}: expected the api's own generated response where the \
                     customization was, got {generated}"
                );
                let (code, held) = read(
                    &router,
                    &format!("/restapis/{origin}/gatewayresponses/{moved_to}"),
                )
                .await;
                assert_eq!(
                    code, 200,
                    "case {case:?}: expected API Gateway to hold the moved customization, got \
                     {code} {held}"
                );
                assert_eq!(
                    (&held["defaultResponse"], &held["statusCode"]),
                    (&json!(false), &json!(row.revised.response_status)),
                    "case {case:?}: expected the customization in force on the response type \
                     the revision names, got {held}"
                );
            }
        }
    }
}
