// SPDX-License-Identifier: CC0-1.0

//! The four `AWS::AppStream::*` types are resource types a template may DECLARE: every
//! operation that submits a template admits a body declaring one, and the catalogue entries
//! behind that say so.
//!
//! The rule under test: **a resource type Amazon Web Services publishes belongs to the
//! catalogue a submitted template is held to, so a body declaring it is admitted** — the half
//! of the rule this crate owns on its own. It is the mirror of `unrecognized_resource_types.rs`,
//! which pins the other direction: a type CloudFormation does NOT know is refused `Template
//! format error: Unrecognized resource types: [<types>]`, and that refusal must never be the
//! answer for a type AWS publishes.
//!
//! What the stack then DOES with the declaration — the call to Amazon AppStream 2.0's own
//! `CreateFleet`, `CreateStack`, `AssociateFleet` and `CreateImageBuilder`, the resource's
//! removal with the stack and the refusals that service answers — needs that service mounted
//! beside this one, so it lives in the router's own cross-service suite
//! (`core/router/tests/all/cloudformation_provisions_appstream_estate.rs`). This suite asserts
//! admission alone, which is what a client sees before any resource is attempted.
//!
//! The rows differ along what the rule generalises over: which of the four types the body
//! declares and how many of them one body carries, the declared properties (a fleet's compute
//! capacity, a stack's user settings, an image builder's agent version, an association's pair
//! of names), whether a name is stated at all, the template spelling (JSON and YAML), and
//! whether the declaration stands beside a resource of another type.

use service_com_amazonaws_cloudformation_cloudformation::state::resource_types::{
    is_published, is_recognized, AWS_RESOURCE_TYPES,
};
use service_com_amazonaws_cloudformation_cloudformation::state::template::{
    composite_identity, composite_identity_properties, name_is_create_only,
    replacement_properties, COMPOSITE_IDENTITY_SEPARATOR,
};

use crate::stack_lifecycle::{call, create_stack, member, router, xml_text};

/// The fixed form of the refusal a type CloudFormation does not know is answered with, which
/// no row here may ever see.
const UNRECOGNIZED_PREFIX: &str = "Template format error: Unrecognized resource types: [";

/// The four types, spelled as a template declares them — the names this suite is about.
const APPSTREAM_FLEET: &str = "AWS::AppStream::Fleet";
const APPSTREAM_STACK: &str = "AWS::AppStream::Stack";
const APPSTREAM_STACK_FLEET_ASSOCIATION: &str = "AWS::AppStream::StackFleetAssociation";
const APPSTREAM_IMAGE_BUILDER: &str = "AWS::AppStream::ImageBuilder";

/// Every one of them, for the catalogue assertions below.
const EVERY_TYPE: &[&str] = &[
    APPSTREAM_FLEET,
    APPSTREAM_IMAGE_BUILDER,
    APPSTREAM_STACK,
    APPSTREAM_STACK_FLEET_ASSOCIATION,
];

/// One image name the published base-image catalog carries, which a fleet or an image builder
/// is launched from. Nothing here provisions, so this is only the value the declaration states.
const IMAGE: &str = "AppStream-WinServer2019-06-17-2024";

/// One row: a template body declaring one or more of the four types, and the name of the stack
/// it is submitted under.
struct Row {
    case: &'static str,
    stack_name: &'static str,
    template: String,
}

fn rows() -> Vec<Row> {
    vec![
        // The issue's own estate: a fleet, a stack and the association that wires them
        // together, in one body, with both published `Ref` values read back through `Outputs`.
        Row {
            case: "a fleet, a stack and the association between them, JSON spelling",
            stack_name: "appstream-estate-admitted",
            template: format!(
                r#"{{"AWSTemplateFormatVersion": "2010-09-09",
                     "Resources": {{
                       "Fleet": {{"Type": "{APPSTREAM_FLEET}",
                         "Properties": {{"Name": "demo-fleet", "ImageName": "{IMAGE}",
                           "InstanceType": "stream.standard.small",
                           "ComputeCapacity": {{"DesiredInstances": 2}},
                           "Tags": [{{"Key": "team", "Value": "platform"}}]}}}},
                       "Stack": {{"Type": "{APPSTREAM_STACK}",
                         "Properties": {{"Name": "demo-stack",
                           "UserSettings": [{{"Action": "FILE_UPLOAD",
                             "Permission": "ENABLED"}}]}}}},
                       "Association": {{"Type": "{APPSTREAM_STACK_FLEET_ASSOCIATION}",
                         "Properties": {{"FleetName": {{"Ref": "Fleet"}},
                           "StackName": {{"Ref": "Stack"}}}}}}}},
                     "Outputs": {{"FleetRef": {{"Value": {{"Ref": "Fleet"}}}},
                       "StackRef": {{"Value": {{"Ref": "Stack"}}}}}}}}"#
            ),
        },
        // A fleet with no `Name` at all: CloudFormation generates the physical name, so the
        // body declares only what the create needs beside it.
        Row {
            case: "a fleet whose name the template does not state",
            stack_name: "appstream-fleet-unnamed",
            template: format!(
                r#"{{"Resources": {{"Fleet": {{"Type": "{APPSTREAM_FLEET}",
                     "Properties": {{"ImageName": "{IMAGE}",
                       "InstanceType": "stream.compute.large"}}}}}}}}"#
            ),
        },
        // The image builder in YAML with short-form intrinsics, the type's own `Tags`, and an
        // agent version pinned to the published `[LATEST]`.
        Row {
            case: "an image builder in the YAML spelling, with Tags and an agent version",
            stack_name: "appstream-builder-yaml-admitted",
            template: format!(
                "\
Resources:
  Builder:
    Type: {APPSTREAM_IMAGE_BUILDER}
    Properties:
      Name: demo-builder
      ImageName: {IMAGE}
      InstanceType: stream.standard.medium
      AppstreamAgentVersion: \"[LATEST]\"
      Tags:
        - Key: owner
          Value: imaging
Outputs:
  BuilderRef:
    Value: !Ref Builder
"
            ),
        },
        // Every one of the four types in one body, beside a resource of another type: the
        // catalogue admits every type a body declares or none of them.
        Row {
            case: "all four types beside a resource of another type",
            stack_name: "appstream-all-four-mixed",
            template: format!(
                r#"{{"Resources": {{
                     "Fleet": {{"Type": "{APPSTREAM_FLEET}",
                       "Properties": {{"Name": "mixed-fleet", "ImageName": "{IMAGE}",
                         "InstanceType": "stream.standard.small"}}}},
                     "Stack": {{"Type": "{APPSTREAM_STACK}",
                       "Properties": {{"Name": "mixed-stack"}}}},
                     "Association": {{"Type": "{APPSTREAM_STACK_FLEET_ASSOCIATION}",
                       "Properties": {{"FleetName": "mixed-fleet",
                         "StackName": "mixed-stack"}}}},
                     "Builder": {{"Type": "{APPSTREAM_IMAGE_BUILDER}",
                       "Properties": {{"Name": "mixed-builder", "ImageName": "{IMAGE}",
                         "InstanceType": "stream.standard.small"}}}},
                     "Topic": {{"Type": "AWS::SNS::Topic",
                       "Properties": {{"TopicName": "appstream-topic"}}}}}}}}"#
            ),
        },
    ]
}

/// Assert one answer admitted the body rather than refusing its resource types.
fn assert_admitted(case: &str, status: u16, body: &str) {
    let message = xml_text(body, "Message").unwrap_or_default();
    assert!(
        !message.starts_with(UNRECOGNIZED_PREFIX),
        "case {case:?}: expected a type Amazon Web Services publishes to be recognised, got \
         {message:?}"
    );
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 for a body declaring a published type, got {status} \
         with body {body}"
    );
}

/// Every operation that submits a template for deployment admits a body declaring any of the
/// four types, and so does the operation whose whole answer is a verdict on the body.
#[tokio::test]
async fn every_operation_that_takes_a_template_admits_the_appstream_types() {
    for row in rows() {
        let router = router();
        let (status, body) = create_stack(&router, row.stack_name, &row.template, &[]).await;
        assert_admitted(row.case, status, &body);
        let stack_id = xml_text(&body, "StackId").unwrap_or_default();
        assert!(
            stack_id.contains(":stack/"),
            "case {:?}: expected CreateStack to answer a stack id, got {body}",
            row.case
        );

        let (status, body) = call(
            &router,
            "ValidateTemplate",
            &[member("TemplateBody", &row.template)],
        )
        .await;
        assert_admitted(row.case, status, &body);

        let (status, body) = call(
            &router,
            "CreateChangeSet",
            &[
                member("StackName", &format!("{}-change-set", row.stack_name)),
                member("ChangeSetName", "a-change-set"),
                member("ChangeSetType", "CREATE"),
                member("TemplateBody", &row.template),
            ],
        )
        .await;
        assert_admitted(row.case, status, &body);
    }
}

/// The catalogue entries the rule rests on: all four types are published and recognised, and a
/// near-miss spelling of any of them still is not.
#[test]
fn the_catalogue_publishes_the_appstream_types() {
    for resource_type in EVERY_TYPE {
        assert!(
            AWS_RESOURCE_TYPES.contains(resource_type),
            "expected {resource_type:?} in the published catalogue, it is absent"
        );
        assert!(
            is_published(resource_type) && is_recognized(resource_type),
            "expected {resource_type:?} to be a type a template may declare, it is not"
        );
        // Amazon AppStream 2.0 publishes no call that renames a fleet, a stack or an image
        // builder: every call that names one takes its `Name`, so a declaration stating
        // another name asks for a different resource.
        assert!(
            name_is_create_only(resource_type),
            "expected {resource_type:?} to take its name as a create-only property, it does not"
        );
    }

    // An association declares no name and that service mints no identifier for one: what
    // identifies the binding is the PAIR it binds, which is what its `Ref` returns and what
    // the record the stack's own deletion acts on carries. Both parts are therefore
    // create-only: re-pointing either side names a different binding.
    assert_eq!(
        composite_identity_properties(APPSTREAM_STACK_FLEET_ASSOCIATION),
        &["FleetName", "StackName"],
        "expected the association's identity to be the pair it binds, got {:?}",
        composite_identity_properties(APPSTREAM_STACK_FLEET_ASSOCIATION)
    );
    assert_eq!(
        replacement_properties(APPSTREAM_STACK_FLEET_ASSOCIATION),
        &["FleetName", "StackName"],
        "expected both parts of the association's identity to be create-only, got {:?}",
        replacement_properties(APPSTREAM_STACK_FLEET_ASSOCIATION)
    );
    // The rows differ along the names the declaration binds and along a part it leaves out: a
    // declaration naming only one side identifies no binding at all.
    let identity_rows: &[(&str, serde_json::Value, Option<String>)] = &[
        (
            "both names stated",
            serde_json::json!({"FleetName": "f1", "StackName": "s1"}),
            Some(format!("f1{COMPOSITE_IDENTITY_SEPARATOR}s1")),
        ),
        (
            "both names stated, other values",
            serde_json::json!({"StackName": "other-stack", "FleetName": "other-fleet"}),
            Some(format!(
                "other-fleet{COMPOSITE_IDENTITY_SEPARATOR}other-stack"
            )),
        ),
        (
            "the fleet alone",
            serde_json::json!({"FleetName": "f1"}),
            None,
        ),
        (
            "the stack alone",
            serde_json::json!({"StackName": "s1"}),
            None,
        ),
    ];
    for (case, properties, expected) in identity_rows {
        let identity = composite_identity(APPSTREAM_STACK_FLEET_ASSOCIATION, properties);
        assert_eq!(
            identity.as_deref(),
            expected.as_deref(),
            "case {case:?}: expected {expected:?}, got {identity:?}"
        );
    }

    // The catalogue is a list of names, not a shape test: a name it does not carry stays
    // unrecognised however close it is to one it does.
    for misspelled in [
        "AWS::AppStream::Fleets",
        "AWS::AppStream::StackFleet",
        "AWS::AppStream::StackFleetAssociations",
        "AWS::AppStream::Builder",
        "AWS::AppStream::NotAThing",
        "AWS::Appstream::Fleet",
    ] {
        assert!(
            !is_recognized(misspelled),
            "expected {misspelled:?} to stay unrecognised, it is recognised"
        );
    }
}

/// And the refusal stays RESERVED for a type CloudFormation does not know: a body declaring a
/// name in that namespace which is no resource type is still refused, naming exactly the types
/// it did not recognise.
#[tokio::test]
async fn a_name_in_the_namespace_that_is_no_type_is_still_refused() {
    let router = router();
    // The rows differ along how many unrecognised names one body carries and whether a
    // recognised type stands beside them.
    let rows: &[(&str, &str, String, &str)] = &[
        (
            "one name in the namespace that is no resource type",
            "appstream-not-a-type",
            r#"{"Resources": {"Thing": {"Type": "AWS::AppStream::NotAThing",
                     "Properties": {"Name": "x"}}}}"#
                .to_string(),
            "AWS::AppStream::NotAThing",
        ),
        (
            "an unrecognised name beside a recognised one",
            "appstream-mixed-unrecognised",
            format!(
                r#"{{"Resources": {{
                     "Fleet": {{"Type": "{APPSTREAM_FLEET}",
                       "Properties": {{"Name": "f", "ImageName": "{IMAGE}",
                         "InstanceType": "stream.standard.small"}}}},
                     "Thing": {{"Type": "AWS::AppStream::Fleets",
                       "Properties": {{"Name": "x"}}}}}}}}"#
            ),
            "AWS::AppStream::Fleets",
        ),
    ];
    for (case, stack_name, template, expected) in rows {
        let (status, body) = create_stack(&router, stack_name, template, &[]).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected the unrecognised type to be refused, got {status} with \
             body {body}"
        );
        let message = xml_text(&body, "Message").unwrap_or_default();
        assert_eq!(
            message,
            format!("{UNRECOGNIZED_PREFIX}{expected}]"),
            "case {case:?}: expected the refusal to name exactly the unrecognised type"
        );
    }
}
