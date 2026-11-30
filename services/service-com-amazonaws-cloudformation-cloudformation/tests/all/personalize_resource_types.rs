// SPDX-License-Identifier: CC0-1.0

//! The four `AWS::Personalize::*` resource types this emulator provisions are types a template
//! may DECLARE, and the catalogue entries behind the declaration say what a resource of each
//! type REPORTS.
//!
//! The rule under test: **a resource type Amazon Web Services publishes is one CreateStack
//! admits, and a type whose documented `Ref` is the ARN the owning service mints is catalogued
//! as such — its identity is service-assigned, so the identifier a resource of it publishes is
//! that ARN rather than the `<stack>-<logical-id>-<suffix>` name CloudFormation generates for a
//! resource whose declaration names none.** This is the half of the rule this crate owns on its
//! own.
//!
//! What the stack then DOES with the declaration — the calls to Amazon Personalize's own
//! `CreateDatasetGroup`, `CreateSchema`, `CreateDataset` and `CreateEventTracker`, the ARNs that
//! service mints, the estate's removal with the stack — needs that service mounted beside this
//! one, so it lives in the router's own cross-service suite
//! (`core/router/tests/all/cloudformation_personalize_estate.rs`).
//!
//! The rows differ along what the rule generalises over: which of the four types the body
//! declares, how many of them stand in one body, whether the declaration carries properties at
//! all, the template spelling (JSON and YAML), and which readers the outputs publish each
//! identifier through.

use service_com_amazonaws_cloudformation_cloudformation::state::resource_types::{
    is_published, is_recognized, AWS_RESOURCE_TYPES,
};
use service_com_amazonaws_cloudformation_cloudformation::state::template::identity_is_service_assigned;

use crate::stack_lifecycle::{call, create_stack, member, router, xml_text};

/// The fixed form of the refusal a type CloudFormation does not know is answered with, which no
/// row here may ever see.
const UNRECOGNIZED_PREFIX: &str = "Template format error: Unrecognized resource types: [";

/// The four types these rows declare, and the one Amazon Personalize type this emulator
/// catalogues but leaves declared-only.
const DATASET_GROUP: &str = "AWS::Personalize::DatasetGroup";
const SCHEMA: &str = "AWS::Personalize::Schema";
const DATASET: &str = "AWS::Personalize::Dataset";
const EVENT_TRACKER: &str = "AWS::Personalize::EventTracker";
const SOLUTION: &str = "AWS::Personalize::Solution";

/// One Avro dataset schema, as the JSON TEXT a `Schema` property carries: the interactions
/// record keyed by user, item and time, which is what Amazon Personalize requires of one.
const INTERACTIONS_SCHEMA: &str = r#"{\"type\": \"record\", \"name\": \"Interactions\", \"fields\": [{\"name\": \"user_id\", \"type\": \"string\"}, {\"name\": \"item_id\", \"type\": \"string\"}, {\"name\": \"timestamp\", \"type\": \"long\"}]}"#;

/// One row: a template body declaring one or more of the types, and the stack name it is
/// submitted under.
struct Row {
    case: &'static str,
    stack_name: &'static str,
    template: String,
}

fn rows() -> Vec<Row> {
    vec![
        // The reported body: the whole estate in one template, with the event tracker whose
        // type the refusal used to name, and each identifier read back through both `Ref` and
        // the type's own `Fn::GetAtt` ARN attribute.
        Row {
            case: "the whole estate, including the event tracker",
            stack_name: "personalize-estate-admitted",
            template: format!(
                r#"{{"AWSTemplateFormatVersion": "2010-09-09",
                     "Resources": {{
                       "Group": {{"Type": "{DATASET_GROUP}",
                         "Properties": {{"Name": "catalogue-group"}}}},
                       "Schema": {{"Type": "{SCHEMA}",
                         "Properties": {{"Name": "catalogue-schema",
                           "Schema": "{INTERACTIONS_SCHEMA}"}}}},
                       "Data": {{"Type": "{DATASET}",
                         "Properties": {{"Name": "catalogue-dataset",
                           "DatasetType": "Interactions",
                           "DatasetGroupArn": {{"Ref": "Group"}},
                           "SchemaArn": {{"Ref": "Schema"}}}}}},
                       "Tracker": {{"Type": "{EVENT_TRACKER}",
                         "Properties": {{"Name": "catalogue-tracker",
                           "DatasetGroupArn": {{"Ref": "Group"}}}}}}}},
                     "Outputs": {{
                       "GroupRef": {{"Value": {{"Ref": "Group"}}}},
                       "GroupArn": {{"Value": {{"Fn::GetAtt": ["Group", "DatasetGroupArn"]}}}},
                       "TrackerRef": {{"Value": {{"Ref": "Tracker"}}}},
                       "TrackerArn": {{"Value": {{"Fn::GetAtt": ["Tracker", "EventTrackerArn"]}}}}}}}}"#
            ),
        },
        // The event tracker ALONE, naming a group another stack holds: the catalogue admits a
        // type whichever company it keeps.
        Row {
            case: "the event tracker alone",
            stack_name: "personalize-tracker-admitted",
            template: format!(
                r#"{{"Resources": {{"Tracker": {{"Type": "{EVENT_TRACKER}",
                       "Properties": {{"Name": "lone-tracker",
                         "DatasetGroupArn": "arn:aws:personalize:us-east-1:000000000000:dataset-group/elsewhere"}}}}}}}}"#
            ),
        },
        // A declaration carrying no properties at all, beside a resource of another service's
        // type: a body is admitted or refused as a whole.
        Row {
            case: "a bare declaration beside another service's type",
            stack_name: "personalize-bare-admitted",
            template: format!(
                r#"{{"Resources": {{
                     "Group": {{"Type": "{DATASET_GROUP}"}},
                     "Topic": {{"Type": "AWS::SNS::Topic",
                       "Properties": {{"TopicName": "personalize-catalogue-topic"}}}}}}}}"#
            ),
        },
        // The YAML spelling with a short-form intrinsic, and the SOLUTION type this emulator
        // catalogues without provisioning — still a type a template may declare.
        Row {
            case: "the YAML spelling, with the solution type beside the group",
            stack_name: "personalize-yaml-admitted",
            template: format!(
                "\
Resources:
  Group:
    Type: {DATASET_GROUP}
    Properties:
      Name: yaml-group
      Domain: VIDEO_ON_DEMAND
  Recommender:
    Type: {SOLUTION}
    Properties:
      Name: yaml-solution
      DatasetGroupArn: !Ref Group
Outputs:
  GroupArn:
    Value: !GetAtt Group.DatasetGroupArn
"
            ),
        },
    ]
}

/// Assert one answer admitted the body rather than refusing its resource types.
fn assert_admitted(case: &str, status: u16, body: &str) {
    let message = xml_text(body, "Message").unwrap_or_default();
    assert!(
        !message.starts_with(UNRECOGNIZED_PREFIX),
        "case {case:?}: expected every type Amazon Web Services publishes to be recognised, got \
         {message:?}"
    );
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 for a body declaring published types, got {status} \
         with body {body}"
    );
}

/// Every operation that submits a template for deployment admits a body declaring these types,
/// and so does the operation whose whole answer is a verdict on the body.
#[tokio::test]
async fn every_operation_that_takes_a_template_admits_the_personalize_types() {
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

/// The catalogue entries the rule rests on: each of the five Amazon Personalize types is
/// published and recognised, a near-miss spelling of one still is not, and the identity of each
/// of the four this emulator provisions is the one that service assigns.
#[test]
fn the_catalogue_publishes_the_personalize_types_and_what_identifies_them() {
    for resource_type in [DATASET_GROUP, SCHEMA, DATASET, EVENT_TRACKER, SOLUTION] {
        assert!(
            AWS_RESOURCE_TYPES.contains(&resource_type),
            "expected {resource_type:?} in the published catalogue, it is absent"
        );
        assert!(
            is_published(resource_type) && is_recognized(resource_type),
            "expected {resource_type:?} to be a type a template may declare, it is not"
        );
    }
    // The catalogue is a list of names, not a shape test: a name it does not carry stays
    // unrecognised however close it is to one it does.
    for misspelled in [
        "AWS::Personalize::EventTrackers",
        "AWS::Personalize::Tracker",
        "AWS::Personalize::DatasetGroups",
        "AWS::Personalise::EventTracker",
    ] {
        assert!(
            !is_recognized(misspelled),
            "expected {misspelled:?} to stay unrecognised, it is recognised"
        );
    }
    // Every call of that service on one of these resources takes its ARN, which each create
    // MINTS, so the identifier in force is the one it answered rather than the name the naming
    // rules computed.
    for resource_type in [DATASET_GROUP, SCHEMA, DATASET, EVENT_TRACKER] {
        assert!(
            identity_is_service_assigned(resource_type),
            "expected the identity of {resource_type:?} to be the one Amazon Personalize \
             assigns, it is not"
        );
    }
}
