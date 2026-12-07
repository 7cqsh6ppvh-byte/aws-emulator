// SPDX-License-Identifier: CC0-1.0

//! The AWS AppConfig EXTENSION a stack declares, and an ASSOCIATION of one, end to end: each
//! exists in AppConfig itself, under the identifier the stack publishes.
//!
//! RULE: for a resource type whose owning service MINTS the resource's identifier, the stack
//! creates the resource through that service's own create and publishes the identifier THAT
//! service answered as the resource's physical id — so the value a client reads out of `Ref`,
//! out of `Fn::GetAtt Id`, out of `DescribeStackResources` or out of a stack output is one that
//! service accepts, and every follow-on call made with it resolves.
//! `AWS::AppConfig::Extension` and `AWS::AppConfig::ExtensionAssociation` are such resources:
//! `CreateExtension` takes the extension's `Name` and no identifier for it, and
//! `CreateExtensionAssociation` takes no identifier at all, and each answers the `Id` AppConfig
//! minted — modelled `Id` with `@pattern ^[a-z0-9]{4,7}$`
//! (`smithy_query(query="operation",operation="CreateExtension")` on that service's model) —
//! which no name CloudFormation decides could satisfy, while an extension's own `Name` is
//! `ExtensionOrParameterName`, `^[^\/#:\n]{1,64}$`: a different value space entirely.
//!
//! `appconfig_estate_provisioning.rs` is the suite for the types of the estate an extension
//! acts on and `appconfig_experiment_provisioning.rs` the suite for an experiment over it;
//! this one is the suite for the extension and its association. The wire harness, the id shape
//! and the reads are shared with them, so one reading of AppConfig's own `restJson1` wire
//! serves all three.
//!
//! The rows differ along what the rule generalises over: whether the template NAMES the
//! extension or leaves CloudFormation to name it, how many of AppConfig's action points the
//! extension acts at, whether the optional members of the create are stated or left out, which
//! spelling a template gives the numeric version lock, and how long the declared name is — up
//! to the bound the owning service's own member publishes. The refusing side is a declaration
//! the owning service will not create an extension from: one stating none of a required
//! property, and one whose name is outside that member's pattern.

use serde_json::{json, Value};
use service_com_amazonaws_cloudformation_cloudformation::state::{resource_status, status};
use smithy_server_runtime::MultiServiceRouter;

use crate::appconfig_estate_provisioning::{
    appconfig, id_of, is_appconfig_id, output, outputs, physical_ids,
};
use crate::refused_resource_sdk_exception::parts;
use crate::stack_lifecycle::{
    call, create_stack, deploy, describe_stack, member, resource_event_reason, router,
    wait_for_the_transition, xml_text,
};

/// The action points AppConfig's workflow publishes, which are the keys an extension's
/// `Actions` map may carry: `ActionPoint`'s own enumeration
/// (`smithy_query(query="shape",shape="ActionPoint")`).
const ACTION_POINTS: &[&str] = &[
    "PRE_CREATE_HOSTED_CONFIGURATION_VERSION",
    "PRE_START_DEPLOYMENT",
    "AT_DEPLOYMENT_TICK",
    "ON_DEPLOYMENT_START",
    "ON_DEPLOYMENT_STEP",
    "ON_DEPLOYMENT_BAKING",
    "ON_DEPLOYMENT_COMPLETE",
    "ON_DEPLOYMENT_ROLLED_BACK",
];

/// The most characters `CreateExtension` takes a name of: `ExtensionOrParameterName`,
/// `^[^\/#:\n]{1,64}$` (that service's own model).
const NAME_MAX_CHARACTERS: usize = 64;

/// That member's whole pattern as the model declares it — the expression AppConfig publishes
/// for the shape, which is what its refusal quotes — and the member path its validation names
/// it by: lower camel, as every AWS validation sentence spells a member.
const NAME_PATTERN: &str = r"^[^\/#:\n]{1,64}$";
const NAME_MEMBER: &str = "name";

/// The name AWS AppConfig's own SDK goes by in the diagnostic it appends to a refused call's
/// message — that model's `sdkId` (`smithy_query(query="service_info")`).
const SDK_SERVICE: &str = "AppConfig";

/// The most action points one extension may act at: `ActionsMap` is
/// `@length(min: 1, max: 5)` (that same model).
const MAX_ACTION_POINTS: usize = 5;

/// The URI an action of these rows invokes: the default event bus of the account, which is the
/// form the resource type's own reference gives a custom EventBridge notification extension.
const EVENT_BUS_URI: &str = "arn:aws:events:us-east-1:000000000000:event-bus/default";

/// An extension's `Actions` as the type declares them: one action per action point named, each
/// invoking the event bus above. The map AppConfig's `ActionsMap` takes is keyed by the action
/// point and valued by a list of exactly one action.
fn actions_at(points: &[&str]) -> Value {
    let mut actions = serde_json::Map::new();
    for point in points {
        actions.insert(
            (*point).to_string(),
            json!([{
                "Name": format!("at-{}", point.to_ascii_lowercase()),
                "Uri": EVENT_BUS_URI
            }]),
        );
    }
    Value::Object(actions)
}

/// The outputs every row publishes: the identifier the extension is known by in each of the
/// places a client reads one, the ARN AppConfig built for it and the version its history opened
/// at.
fn extension_outputs() -> Value {
    json!({
        "ExtensionRef": { "Value": { "Ref": "Extension" } },
        "ExtensionId": { "Value": { "Fn::GetAtt": ["Extension", "Id"] } },
        "ExtensionArn": { "Value": { "Fn::GetAtt": ["Extension", "Arn"] } },
        "ExtensionName": { "Value": { "Fn::GetAtt": ["Extension", "Name"] } },
        "ExtensionVersion": { "Value": { "Fn::GetAtt": ["Extension", "VersionNumber"] } }
    })
}

/// One row of the table: a whole template declaring an extension, and what the extension
/// AppConfig holds is expected to report.
struct Extension {
    case: &'static str,
    stack: &'static str,
    /// The template body: the extension and the outputs a client reads its identifiers out of.
    template: String,
    /// The `Name` the extension is expected to carry, or `None` where CloudFormation named it —
    /// in which case the name the stack reports for the resource is what it must carry.
    name: Option<String>,
    /// The description it is expected to carry, or `None` where the declaration states none.
    description: Option<&'static str>,
    /// The action points it is expected to act at.
    action_points: &'static [&'static str],
    /// The names of the parameters it is expected to accept, in declaration order.
    parameters: &'static [&'static str],
}

/// A whole template for one extension declaration.
fn template_of(properties: Value) -> String {
    json!({
        "Resources": { "Extension": { "Type": "AWS::AppConfig::Extension", "Properties": properties } },
        "Outputs": extension_outputs()
    })
    .to_string()
}

/// The extensions the rule is asserted over.
fn extensions() -> Vec<Extension> {
    // The longest name the owning service's own member admits, which a declaration may state
    // whole: the bound is 64 characters and this is exactly that many.
    let longest = "a".repeat(NAME_MAX_CHARACTERS);
    vec![
        Extension {
            case: "a name the template states, a description, two action points, a parameter \
                   and tags",
            stack: "appconfig-extension-named",
            template: template_of(json!({
                "Name": "a-named-extension",
                "Description": "the extension the stack declared",
                "Actions": actions_at(&["ON_DEPLOYMENT_START", "ON_DEPLOYMENT_COMPLETE"]),
                "Parameters": {
                    "topic": { "Description": "where the notice goes", "Required": false }
                },
                "Tags": [{ "Key": "Stage", "Value": "beta" }]
            })),
            name: Some("a-named-extension".to_string()),
            description: Some("the extension the stack declared"),
            action_points: &["ON_DEPLOYMENT_COMPLETE", "ON_DEPLOYMENT_START"],
            parameters: &["topic"],
        },
        Extension {
            case: "a name CloudFormation generates, only the required actions, the version lock \
                   as the text a parameter resolves to",
            stack: "appconfig-extension-generated",
            template: template_of(json!({
                "Actions": actions_at(&["PRE_START_DEPLOYMENT"]),
                "LatestVersionNumber": "0"
            })),
            name: None,
            description: None,
            action_points: &["PRE_START_DEPLOYMENT"],
            parameters: &[],
        },
        Extension {
            case: "a name of the greatest length the owning service admits, and an action at a \
                   point no other row names",
            stack: "appconfig-extension-longest-name",
            template: template_of(json!({
                "Name": longest.clone(),
                "Actions": actions_at(&["AT_DEPLOYMENT_TICK"]),
                "LatestVersionNumber": 0
            })),
            name: Some(longest.clone()),
            description: None,
            action_points: &["AT_DEPLOYMENT_TICK"],
            parameters: &[],
        },
        Extension {
            case: "as many action points as the owning service's own map admits",
            stack: "appconfig-extension-every-action-point",
            template: template_of(json!({
                "Name": "a-fully-acting-extension",
                "Actions": actions_at(&ACTION_POINTS[..MAX_ACTION_POINTS])
            })),
            name: Some("a-fully-acting-extension".to_string()),
            description: None,
            // The first five published points, in the sorted order a reported map carries them.
            action_points: &[
                "AT_DEPLOYMENT_TICK",
                "ON_DEPLOYMENT_START",
                "ON_DEPLOYMENT_STEP",
                "PRE_CREATE_HOSTED_CONFIGURATION_VERSION",
                "PRE_START_DEPLOYMENT",
            ],
            parameters: &[],
        },
    ]
}

/// Read one extension back through AppConfig's own wire, by the identifier the stack published
/// — the call the reported defect answered `ResourceNotFoundException` for.
async fn get_extension(router: &MultiServiceRouter, identifier: &str) -> (u16, Value) {
    appconfig(router, "GET", &format!("/extensions/{identifier}"), None).await
}

/// Read one extension association back through that same wire, by the id the stack published.
async fn get_extension_association(
    router: &MultiServiceRouter,
    identifier: &str,
) -> (u16, Value) {
    appconfig(
        router,
        "GET",
        &format!("/extensionassociations/{identifier}"),
        None,
    )
    .await
}

/// The action points a reported `Actions` map carries, sorted.
fn reported_points(document: &Value) -> Vec<String> {
    let mut points: Vec<String> = document
        .get("Actions")
        .and_then(Value::as_object)
        .map(|actions| actions.keys().cloned().collect())
        .unwrap_or_default();
    points.sort();
    points
}

/// The extension a stack declared exists in AppConfig under the id the stack publishes, that id
/// is of the form the owning service mints, and `Ref`, `Fn::GetAtt Id` and the per-resource
/// report all carry that one value.
#[tokio::test]
async fn a_declared_extension_exists_under_the_published_id() {
    for extension in extensions() {
        let router = router();
        let Extension {
            case,
            stack,
            template,
            name,
            description,
            action_points,
            parameters,
        } = &extension;
        deploy(&router, stack, template).await;

        let reported = physical_ids(&router, case, stack).await;
        let published = outputs(&router, case, stack).await;
        let extension_id = output(case, &published, "ExtensionId");
        let extension_ref = output(case, &published, "ExtensionRef");
        let reported_name = output(case, &published, "ExtensionName");
        let published_arn = output(case, &published, "ExtensionArn");
        let published_version = output(case, &published, "ExtensionVersion");

        assert!(
            is_appconfig_id(&extension_id),
            "case {case:?}: expected Fn::GetAtt Id to be an id of the form AppConfig mints \
             (4-7 lowercase alphanumerics), got {extension_id:?}"
        );
        assert_eq!(
            extension_ref, extension_id,
            "case {case:?}: expected Ref and Fn::GetAtt Id to be the one identity, got \
             {extension_ref:?} and {extension_id:?}"
        );
        let physical = id_of(case, &reported, "Extension");
        assert_eq!(
            physical, extension_id,
            "case {case:?}: expected the reported physical resource id to be the published id, \
             got {physical:?} and {extension_id:?}"
        );

        let (status, document) = get_extension(&router, &extension_id).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected GetExtension({extension_id}) to answer 200, got {status} \
             with {document}"
        );
        assert_eq!(
            document.get("Id").and_then(Value::as_str),
            Some(extension_id.as_str()),
            "case {case:?}: expected the extension to report the published id, got {document}"
        );
        // The NAME the create was made under is the name CloudFormation decided — the one the
        // declaration asked for, or the one the naming rules generated, which is the name the
        // stack reports for the resource.
        let expected_name = name.clone().unwrap_or_else(|| reported_name.clone());
        assert_eq!(
            document.get("Name").and_then(Value::as_str),
            Some(expected_name.as_str()),
            "case {case:?}: expected the extension to carry the name {expected_name:?}, got \
             {document}"
        );
        assert_eq!(
            document.get("Description").and_then(Value::as_str),
            *description,
            "case {case:?}: expected the declared description {description:?}, got {document}"
        );
        let points = reported_points(&document);
        assert_eq!(
            points, *action_points,
            "case {case:?}: expected the extension to act at {action_points:?}, got {document}"
        );
        for point in *action_points {
            let action = document.pointer(&format!("/Actions/{point}/0")).cloned();
            assert_eq!(
                action
                    .as_ref()
                    .and_then(|action| action.get("Uri"))
                    .and_then(Value::as_str),
                Some(EVENT_BUS_URI),
                "case {case:?}: expected the action at {point} to invoke the declared URI, got \
                 {action:?}"
            );
        }
        let declared_parameters: Vec<String> = parameters.iter().map(ToString::to_string).collect();
        let mut reported_parameters: Vec<String> = document
            .get("Parameters")
            .and_then(Value::as_object)
            .map(|carried| carried.keys().cloned().collect())
            .unwrap_or_default();
        reported_parameters.sort();
        assert_eq!(
            reported_parameters, declared_parameters,
            "case {case:?}: expected the declared parameters {declared_parameters:?}, got \
             {document}"
        );
        // The version the create opened the extension's history at, which is what the type's
        // own `VersionNumber` attribute publishes.
        assert_eq!(
            document.get("VersionNumber").and_then(Value::as_i64),
            Some(1),
            "case {case:?}: expected a first create to open version 1, got {document}"
        );
        assert_eq!(
            published_version, "1",
            "case {case:?}: expected Fn::GetAtt VersionNumber to be the version the create \
             opened, got {published_version:?}"
        );
        // The ARN the stack publishes is the one AppConfig built for the extension, not a value
        // computed from the name.
        assert_eq!(
            document.get("Arn").and_then(Value::as_str),
            Some(published_arn.as_str()),
            "case {case:?}: expected Fn::GetAtt Arn to be the ARN AppConfig reports \
             ({published_arn:?}), got {document}"
        );
    }
}

/// The follow-on calls a client makes with the identifier the stack published resolve: an
/// association created against the published id binds that extension, and the extension answers
/// an update made through the same identifier.
#[tokio::test]
async fn a_client_call_on_the_published_extension_id_resolves() {
    let router = router();
    let case = "an association and an update made on the published identifier";
    let stack = "appconfig-extension-follow-on";
    let mut template: Value =
        serde_json::from_str(&template_of(json!({
            "Name": "a-followed-on-extension",
            "Actions": actions_at(&["ON_DEPLOYMENT_START"])
        })))
        .expect("the template is JSON");
    template["Resources"]["Application"] = json!({
        "Type": "AWS::AppConfig::Application",
        "Properties": { "Name": "an-extended-application" }
    });
    template["Outputs"]["ApplicationId"] = json!({ "Value": { "Ref": "Application" } });
    deploy(&router, stack, &template.to_string()).await;

    let published = outputs(&router, case, stack).await;
    let extension_id = output(case, &published, "ExtensionId");
    let application_id = output(case, &published, "ApplicationId");

    let (status, document) = appconfig(
        &router,
        "POST",
        "/extensionassociations",
        Some(&json!({
            "ExtensionIdentifier": extension_id,
            "ResourceIdentifier": application_id
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: expected CreateExtensionAssociation on the published identifier to \
         answer 201, got {status} with {document}"
    );
    let association_id = document
        .get("Id")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    assert!(
        is_appconfig_id(&association_id),
        "case {case:?}: expected the association to carry an id of the form AppConfig mints, \
         got {document}"
    );
    assert!(
        document
            .get("ExtensionArn")
            .and_then(Value::as_str)
            .is_some_and(|arn| arn.contains(&extension_id)),
        "case {case:?}: expected the association to name the published extension, got {document}"
    );

    let (status, document) = appconfig(
        &router,
        "PATCH",
        &format!("/extensions/{extension_id}"),
        Some(&json!({ "Description": "configured by its client" })),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected UpdateExtension on the published identifier to answer 200, got \
         {status} with {document}"
    );
    assert_eq!(
        document.get("Description").and_then(Value::as_str),
        Some("configured by its client"),
        "case {case:?}: expected the client's change to reach the extension, got {document}"
    );
}

/// An association a template declares exists in AppConfig under the id the stack publishes, and
/// binds the extension and the resource the declaration named.
#[tokio::test]
async fn a_declared_association_exists_under_the_published_id() {
    let router = router();
    let case = "an association of a declared extension to a declared application";
    let stack = "appconfig-extension-association";
    let template = json!({
        "Resources": {
            "Application": {
                "Type": "AWS::AppConfig::Application",
                "Properties": { "Name": "an-associated-application" }
            },
            "Extension": {
                "Type": "AWS::AppConfig::Extension",
                "Properties": {
                    "Name": "an-associated-extension",
                    "Actions": actions_at(&["ON_DEPLOYMENT_START"]),
                    "Parameters": { "topic": { "Required": true } }
                }
            },
            "Association": {
                "Type": "AWS::AppConfig::ExtensionAssociation",
                "Properties": {
                    "ExtensionIdentifier": { "Ref": "Extension" },
                    "ResourceIdentifier": { "Ref": "Application" },
                    "ExtensionVersionNumber": 1,
                    "Parameters": { "topic": "a-topic-arn" }
                }
            }
        },
        "Outputs": {
            "ApplicationId": { "Value": { "Ref": "Application" } },
            "ExtensionId": { "Value": { "Ref": "Extension" } },
            "AssociationRef": { "Value": { "Ref": "Association" } },
            "AssociationId": { "Value": { "Fn::GetAtt": ["Association", "Id"] } },
            "AssociationArn": { "Value": { "Fn::GetAtt": ["Association", "Arn"] } },
            "AssociationResourceArn": {
                "Value": { "Fn::GetAtt": ["Association", "ResourceArn"] }
            }
        }
    })
    .to_string();
    deploy(&router, stack, &template).await;

    let reported = physical_ids(&router, case, stack).await;
    let published = outputs(&router, case, stack).await;
    let association_id = output(case, &published, "AssociationId");
    let association_ref = output(case, &published, "AssociationRef");
    let extension_id = output(case, &published, "ExtensionId");
    let application_id = output(case, &published, "ApplicationId");
    let published_arn = output(case, &published, "AssociationArn");
    let resource_arn = output(case, &published, "AssociationResourceArn");

    assert!(
        is_appconfig_id(&association_id),
        "case {case:?}: expected Fn::GetAtt Id to be an id of the form AppConfig mints, got \
         {association_id:?}"
    );
    assert_eq!(
        association_ref, association_id,
        "case {case:?}: expected Ref and Fn::GetAtt Id to be the one identity, got \
         {association_ref:?} and {association_id:?}"
    );
    assert_eq!(
        id_of(case, &reported, "Association"),
        association_id,
        "case {case:?}: expected the reported physical resource id to be the published id, got \
         {reported:?}"
    );

    let (status, document) = get_extension_association(&router, &association_id).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected GetExtensionAssociation({association_id}) to answer 200, got \
         {status} with {document}"
    );
    assert_eq!(
        document.get("Arn").and_then(Value::as_str),
        Some(published_arn.as_str()),
        "case {case:?}: expected Fn::GetAtt Arn to be the ARN AppConfig reports, got {document}"
    );
    assert!(
        document
            .get("ExtensionArn")
            .and_then(Value::as_str)
            .is_some_and(|arn| arn.contains(&extension_id)),
        "case {case:?}: expected the association to bind the extension the stack published \
         ({extension_id}), got {document}"
    );
    assert_eq!(
        document.get("ResourceArn").and_then(Value::as_str),
        Some(resource_arn.as_str()),
        "case {case:?}: expected Fn::GetAtt ResourceArn to be the ARN AppConfig reports, got \
         {document}"
    );
    assert!(
        resource_arn.contains(&application_id),
        "case {case:?}: expected the association to bind the application the stack published \
         ({application_id}), got {resource_arn:?}"
    );
    assert_eq!(
        document.get("ExtensionVersionNumber").and_then(Value::as_i64),
        Some(1),
        "case {case:?}: expected the declared extension version, got {document}"
    );
    assert_eq!(
        document
            .pointer("/Parameters/topic")
            .and_then(Value::as_str),
        Some("a-topic-arn"),
        "case {case:?}: expected the declared parameter value, got {document}"
    );
}

/// A CHANGED declaration reaches the extension that exists, in place: the members
/// `UpdateExtension` takes are applied to the extension the stack already published, which
/// keeps its identity, and the change is observable through a later read.
#[tokio::test]
async fn a_changed_declaration_reaches_the_extension_in_place() {
    let router = router();
    let case = "a changed description and a changed action set";
    let stack = "appconfig-extension-updated";
    let template = template_of(json!({
        "Name": "an-updated-extension",
        "Description": "as first declared",
        "Actions": actions_at(&["ON_DEPLOYMENT_START"])
    }));
    deploy(&router, stack, &template).await;

    let published = outputs(&router, case, stack).await;
    let extension_id = output(case, &published, "ExtensionId");

    let mut updated: Value = serde_json::from_str(&template).expect("the template is JSON");
    let properties = &mut updated["Resources"]["Extension"]["Properties"];
    properties["Description"] = json!("as the update declares it");
    properties["Actions"] = actions_at(&["ON_DEPLOYMENT_COMPLETE"]);
    let (status, body) = call(
        &router,
        "UpdateStack",
        &[
            member("StackName", stack),
            member("TemplateBody", &updated.to_string()),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected UpdateStack to accept the changed template, got {status} with \
         {body}"
    );
    wait_for_the_transition().await;
    let (status, body) = describe_stack(&router, stack).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected DescribeStacks to answer, got {status} with {body}"
    );
    assert_eq!(
        xml_text(&body, "StackStatus").as_deref(),
        Some(status::UPDATE_COMPLETE),
        "case {case:?}: expected the update to complete, got {body}"
    );
    // The extension was CHANGED, not replaced: the identifier the stack published before the
    // update is still the one it publishes and the one AppConfig holds the extension under.
    let republished = outputs(&router, case, stack).await;
    assert_eq!(
        output(case, &republished, "ExtensionId"),
        extension_id,
        "case {case:?}: expected the extension to keep its identity across the update, got \
         {republished:?}"
    );

    let (status, document) = get_extension(&router, &extension_id).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected GetExtension to answer 200, got {status} with {document}"
    );
    assert_eq!(
        document.get("Description").and_then(Value::as_str),
        Some("as the update declares it"),
        "case {case:?}: expected the changed description, got {document}"
    );
    assert_eq!(
        reported_points(&document),
        vec!["ON_DEPLOYMENT_COMPLETE".to_string()],
        "case {case:?}: expected the changed action set, got {document}"
    );
}

/// Deleting the stack takes the extension away in AppConfig: the identifier the stack published
/// no longer resolves, so the stack's deletion really removed what its creation really made —
/// and the refusal a client then reads is the modelled not-found of that read.
#[tokio::test]
async fn deleting_the_stack_removes_the_extension() {
    let router = router();
    let case = "the extension's own deletion";
    let stack = "appconfig-extension-deleted";
    let template = template_of(json!({
        "Name": "a-deleted-extension",
        "Actions": actions_at(&["ON_DEPLOYMENT_START"])
    }));
    deploy(&router, stack, &template).await;

    let published = outputs(&router, case, stack).await;
    let extension_id = output(case, &published, "ExtensionId");
    let (status, document) = get_extension(&router, &extension_id).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the extension to be readable while the stack owns it, got \
         {status} with {document}"
    );

    let (status, body) = call(&router, "DeleteStack", &[member("StackName", stack)]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: DeleteStack answered {status} with {body}"
    );
    wait_for_the_transition().await;

    let (status, document) = get_extension(&router, &extension_id).await;
    assert_eq!(
        status, 404,
        "case {case:?}: expected the extension to be gone from AppConfig, got {status} with \
         {document}"
    );
    // The not-found of a read is the one refusal that answers for an extension this account no
    // longer holds, and its wording names the account rather than the identifier that was
    // asked about.
    assert!(
        document
            .get("Message")
            .and_then(Value::as_str)
            .is_some_and(|message| message.starts_with("Extension could not be found for account")),
        "case {case:?}: expected the modelled not-found wording, got {document}"
    );
}

/// One declaration the owning service will not create an extension from.
struct Refused {
    case: &'static str,
    stack: &'static str,
    /// The extension's own properties.
    properties: Value,
}

/// The refusing rows: a declaration stating none of the actions the create requires, and names
/// outside the pattern that member publishes — one per character `ExtensionOrParameterName`
/// excludes, and one longer than its bound.
fn refused_extensions() -> Vec<Refused> {
    let complete = json!({
        "Name": "a-refused-extension",
        "Actions": actions_at(&["ON_DEPLOYMENT_START"])
    });
    let named = |name: String| -> Value {
        let mut properties = complete.clone();
        properties["Name"] = Value::String(name);
        properties
    };
    vec![
        Refused {
            case: "an extension stating none of the actions it performs",
            stack: "appconfig-extension-without-actions",
            properties: json!({ "Name": "an-actionless-extension" }),
        },
        Refused {
            case: "a name carrying a slash, which the member's pattern excludes",
            stack: "appconfig-extension-name-with-slash",
            properties: named("a/slashed-extension".to_string()),
        },
        Refused {
            case: "a name carrying a hash, which the member's pattern excludes",
            stack: "appconfig-extension-name-with-hash",
            properties: named("a#hashed-extension".to_string()),
        },
        Refused {
            case: "a name carrying a colon, which the member's pattern excludes",
            stack: "appconfig-extension-name-with-colon",
            properties: named("a:coloned-extension".to_string()),
        },
        Refused {
            case: "a name one character past the length the member admits",
            stack: "appconfig-extension-name-too-long",
            properties: named("a".repeat(NAME_MAX_CHARACTERS + 1)),
        },
        Refused {
            case: "one action point more than the owning service's own map admits",
            stack: "appconfig-extension-too-many-action-points",
            properties: {
                let mut properties = complete.clone();
                properties["Actions"] = actions_at(&ACTION_POINTS[..MAX_ACTION_POINTS + 1]);
                properties
            },
        },
    ]
}

/// A declaration the owning service could not create an extension from fails the resource: the
/// stack does not report `CREATE_COMPLETE`, so nothing publishes an identifier for an extension
/// nobody created.
#[tokio::test]
async fn a_refused_extension_declaration_fails_the_resource() {
    let router = router();
    for refused in refused_extensions() {
        let Refused {
            case,
            stack,
            properties,
        } = &refused;
        let template =
            json!({ "Resources": { "Extension": { "Type": "AWS::AppConfig::Extension", "Properties": properties } } })
                .to_string();
        let (status, body) = create_stack(&router, stack, &template, &[]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected CreateStack to accept the template, got {status} with {body}"
        );
        wait_for_the_transition().await;
        let (status, body) = describe_stack(&router, stack).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected DescribeStacks to answer, got {status} with {body}"
        );
        let reported = xml_text(&body, "StackStatus").unwrap_or_default();
        assert_ne!(
            reported, status::CREATE_COMPLETE,
            "case {case:?}: expected the stack NOT to report the create complete, got {body}"
        );
    }
}

/// A declaration whose NAME is outside the pattern the owning service's own member publishes
/// reports that service's own refusal: the failed resource's reason quotes the validation
/// sentence AppConfig words, naming the member and the pattern it must satisfy, beside the
/// diagnostic its SDK appends and the class the refusal falls in.
#[tokio::test]
async fn a_name_outside_the_members_pattern_reports_appconfigs_own_refusal() {
    let router = router();
    let case = "a name carrying a slash, which the member's pattern excludes";
    let stack = "appconfig-extension-refusal-wording";
    let name = "a/slashed-extension";
    let template = json!({
        "Resources": {
            "Extension": {
                "Type": "AWS::AppConfig::Extension",
                "Properties": { "Name": name, "Actions": actions_at(&["ON_DEPLOYMENT_START"]) }
            }
        }
    })
    .to_string();
    let (status, body) = create_stack(&router, stack, &template, &[]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected CreateStack to accept the template, got {status} with {body}"
    );
    wait_for_the_transition().await;
    let (status, body) = describe_stack(&router, stack).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected DescribeStacks to answer, got {status} with {body}"
    );
    assert_ne!(
        xml_text(&body, "StackStatus").unwrap_or_default(),
        status::CREATE_COMPLETE,
        "case {case:?}: expected the stack NOT to report the create complete, got {body}"
    );

    let reason =
        resource_event_reason(&router, stack, "Extension", resource_status::CREATE_FAILED).await;
    let (quoted, class) = parts(case, &reason);
    // The validation sentence AppConfig words for a value its own member will not take: the
    // envelope, the value echoed back, the member named as that service's validation names it,
    // and the expression the value had to satisfy — which for this shape is the pattern the
    // model declares, anchors and all.
    let says = format!(
        "1 validation error detected: Value '{name}' at '{NAME_MEMBER}' failed to satisfy \
         constraint: Member must satisfy regular expression pattern: {NAME_PATTERN}"
    );
    assert!(
        quoted.starts_with(&says),
        "case {case:?}: expected AppConfig's own validation sentence {says:?}, got {reason:?}"
    );
    assert!(
        quoted.ends_with(&format!(
            " (Service: {SDK_SERVICE}, Status Code: 400, Request ID: {})",
            quoted
                .rsplit_once("Request ID: ")
                .map(|(_, id)| id.trim_end_matches(')'))
                .unwrap_or_default()
        )),
        "case {case:?}: expected the diagnostic AppConfig's own SDK appends — the service, the \
         status it answered and the id of the call, got {reason:?}"
    );
    assert_eq!(
        class, "InvalidRequest",
        "case {case:?}: expected the class a refused request falls in, got {reason:?}"
    );
}

/// An association whose declaration names no extension, or no resource to attach it to,
/// describes no association that could be made: the resource fails and the stack does not
/// report success.
#[tokio::test]
async fn an_incomplete_association_declaration_fails_the_resource() {
    let router = router();
    let cases: &[(&str, &str, Value)] = &[
        (
            "an association naming no extension",
            "appconfig-association-without-extension",
            json!({ "ResourceIdentifier": { "Ref": "Application" } }),
        ),
        (
            "an association naming no resource",
            "appconfig-association-without-resource",
            json!({ "ExtensionIdentifier": { "Ref": "Extension" } }),
        ),
        (
            "an association naming an extension nothing answers to",
            "appconfig-association-unknown-extension",
            json!({
                "ExtensionIdentifier": "zzzzzzz",
                "ResourceIdentifier": { "Ref": "Application" }
            }),
        ),
    ];
    for (case, stack, properties) in cases {
        let template = json!({
            "Resources": {
                "Application": { "Type": "AWS::AppConfig::Application" },
                "Extension": {
                    "Type": "AWS::AppConfig::Extension",
                    "Properties": { "Actions": actions_at(&["ON_DEPLOYMENT_START"]) }
                },
                "Association": {
                    "Type": "AWS::AppConfig::ExtensionAssociation",
                    "Properties": properties
                }
            }
        })
        .to_string();
        let (status, body) = create_stack(&router, stack, &template, &[]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected CreateStack to accept the template, got {status} with {body}"
        );
        wait_for_the_transition().await;
        let (status, body) = describe_stack(&router, stack).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected DescribeStacks to answer, got {status} with {body}"
        );
        let reported = xml_text(&body, "StackStatus").unwrap_or_default();
        assert_ne!(
            reported, status::CREATE_COMPLETE,
            "case {case:?}: expected the stack NOT to report the create complete, got {body}"
        );
    }
}
