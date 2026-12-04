// SPDX-License-Identifier: CC0-1.0

//! The two `AWS::ARCZonalShift::*` resource types are types a template may DECLARE: every
//! operation that submits a template admits a body declaring one, and the catalogue entries
//! behind that say what a resource of each type is identified by and reports.
//!
//! The rule under test: **a resource type Amazon Web Services publishes belongs to the
//! catalogue a submitted template is held to, so a body declaring it is admitted and the type
//! reports the identity and the return values its own schema publishes** — the half of the rule
//! this crate owns on its own. It is the mirror of `unrecognized_resource_types.rs`, which pins
//! the other direction: a type CloudFormation does NOT know is refused `Template format error:
//! Unrecognized resource types: [<types>]`, and that refusal must never be the answer for a
//! type AWS publishes.
//!
//! What the stack then DOES with the declaration — the calls to Amazon Application Recovery
//! Controller's own practice-run, zonal-autoshift and notification-status APIs, the
//! configuration a client reads back, its removal with the stack and the refusals it answers —
//! needs that service mounted beside this one, so it lives in the router's own cross-service
//! suite (`core/router/tests/all/cloudformation_provisions_arc_zonal_shift_configuration.rs`).
//! This suite asserts admission and the per-type catalogue entries, which is what a client sees
//! before any resource is attempted.
//!
//! The rows differ along what the rule generalises over: which of the two types is declared,
//! which records a zonal autoshift configuration states (the status alone, the practice run
//! configuration alone, both together), the template spelling (JSON and YAML), how many
//! resources one body declares, and whether the declaration stands beside a resource of another
//! type.

use service_com_amazonaws_cloudformation_cloudformation::state::primary_identifier;
use service_com_amazonaws_cloudformation_cloudformation::state::property_validation::enum_properties::{
    ARC_OBSERVER_NOTIFICATION_STATUS_VALUES, ARC_ZONAL_AUTOSHIFT_STATUS_VALUES,
};
use service_com_amazonaws_cloudformation_cloudformation::state::resource_types::{
    is_published, is_recognized, AWS_RESOURCE_TYPES,
};
use service_com_amazonaws_cloudformation_cloudformation::state::template::{
    name_property_candidates, published_attribute_names,
};

use crate::stack_lifecycle::{call, create_stack, member, router, xml_text};

/// The two resource types under test, spelled as AWS's own resource-type reference publishes
/// them.
const NOTIFICATION_STATUS: &str = "AWS::ARCZonalShift::AutoshiftObserverNotificationStatus";
const ZONAL_AUTOSHIFT_CONFIGURATION: &str = "AWS::ARCZonalShift::ZonalAutoshiftConfiguration";

/// The fixed form of the refusal a type CloudFormation does not know is answered with, which
/// no row here may ever see.
const UNRECOGNIZED_PREFIX: &str = "Template format error: Unrecognized resource types: [";

/// The managed resource the bodies below configure: one of the resources ARC reports for this
/// account, in the ARN form `ResourceIdentifier` documents ("the identifier is the Amazon
/// Resource Name (ARN) for the resource").
const MANAGED_RESOURCE: &str =
    "arn:aws:elasticloadbalancing:us-east-1:000000000000:loadbalancer/app/zonal-shift-alb/73e2d6bc24d8a067";

/// The CloudWatch alarm a practice run configuration ends a run on.
const OUTCOME_ALARM: &str = "arn:aws:cloudwatch:us-east-1:000000000000:alarm:practice-run-outcome";

/// One row: a template body declaring one of the types, and the name of the stack it is
/// submitted under.
struct Row {
    case: &'static str,
    stack_name: &'static str,
    template: String,
}

fn rows() -> Vec<Row> {
    vec![
        // The account's own setting, with both of its published return values read back
        // through `Outputs`.
        Row {
            case: "the account's notification setting, with every return value read back",
            stack_name: "arc-observer-notification-admitted",
            template: format!(
                r#"{{"AWSTemplateFormatVersion": "2010-09-09",
                     "Resources": {{"Notification": {{"Type": "{NOTIFICATION_STATUS}",
                       "Properties": {{"Status": "ENABLED"}}}}}},
                     "Outputs": {{"NotificationRef": {{"Value": {{"Ref": "Notification"}}}},
                       "AccountId": {{"Value": {{"Fn::GetAtt": ["Notification", "AccountId"]}}}},
                       "Region": {{"Value": {{"Fn::GetAtt": ["Notification", "Region"]}}}}}}}}"#
            ),
        },
        // A zonal autoshift configuration stating the status alone.
        Row {
            case: "a zonal autoshift configuration stating the status alone",
            stack_name: "arc-zonal-autoshift-status",
            template: format!(
                r#"{{"Resources": {{"Configuration": {{
                     "Type": "{ZONAL_AUTOSHIFT_CONFIGURATION}",
                     "Properties": {{"ResourceIdentifier": "{MANAGED_RESOURCE}",
                       "ZonalAutoshiftStatus": "DISABLED"}}}}}}}}"#
            ),
        },
        // ...and one stating the practice run configuration, with the blockers that
        // configuration admits beside the alarms it requires.
        Row {
            case: "a zonal autoshift configuration stating the practice run configuration",
            stack_name: "arc-zonal-autoshift-practice-run",
            template: format!(
                r#"{{"Resources": {{"Configuration": {{
                     "Type": "{ZONAL_AUTOSHIFT_CONFIGURATION}",
                     "Properties": {{"ResourceIdentifier": "{MANAGED_RESOURCE}",
                       "PracticeRunConfiguration": {{
                         "OutcomeAlarms": [{{"Type": "CLOUDWATCH",
                           "AlarmIdentifier": "{OUTCOME_ALARM}"}}],
                         "BlockedWindows": ["Mon:18:30-Mon:19:30"],
                         "BlockedDates": ["2026-12-25"]}}}}}}}},
                     "Outputs": {{"ConfigurationRef": {{"Value": {{"Ref": "Configuration"}}}}}}}}"#
            ),
        },
        // The YAML spelling, with both records and a short-form intrinsic.
        Row {
            case: "the YAML spelling, with both records of the configuration",
            stack_name: "arc-zonal-autoshift-yaml",
            template: format!(
                "\
Resources:
  Configuration:
    Type: {ZONAL_AUTOSHIFT_CONFIGURATION}
    Properties:
      ResourceIdentifier: {MANAGED_RESOURCE}
      ZonalAutoshiftStatus: ENABLED
      PracticeRunConfiguration:
        OutcomeAlarms:
          - Type: CLOUDWATCH
            AlarmIdentifier: {OUTCOME_ALARM}
Outputs:
  ConfigurationRef:
    Value: !Ref Configuration
"
            ),
        },
        // Both types in one body, beside a resource of another type: the catalogue admits
        // every type a body declares or none of them.
        Row {
            case: "both types beside a resource of another type",
            stack_name: "arc-zonal-shift-mixed",
            template: format!(
                r#"{{"Resources": {{
                     "Notification": {{"Type": "{NOTIFICATION_STATUS}",
                       "Properties": {{"Status": "ENABLED"}}}},
                     "Configuration": {{"Type": "{ZONAL_AUTOSHIFT_CONFIGURATION}",
                       "Properties": {{"ResourceIdentifier": "{MANAGED_RESOURCE}",
                         "ZonalAutoshiftStatus": "DISABLED"}}}},
                     "Topic": {{"Type": "AWS::SNS::Topic",
                       "Properties": {{"TopicName": "arc-zonal-shift-topic"}}}}}}}}"#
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

/// Every operation that submits a template for deployment admits a body declaring either type,
/// and so does the operation whose whole answer is a verdict on the body.
#[tokio::test]
async fn every_operation_that_takes_a_template_admits_the_arc_zonal_shift_types() {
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

/// The catalogue entries the rule rests on: both types are published and recognised, a
/// near-miss spelling of either still is not, and each type reports the identity and the return
/// values its own schema publishes.
#[test]
fn the_catalogue_publishes_both_arc_zonal_shift_types_and_what_they_return() {
    for resource_type in [NOTIFICATION_STATUS, ZONAL_AUTOSHIFT_CONFIGURATION] {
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
        "AWS::ARCZonalShift::AutoshiftObserverNotification",
        "AWS::ARCZonalShift::ZonalAutoshiftConfigurations",
        "AWS::ARCZonalShift::ZonalShift",
        "AWS::ArcZonalShift::ZonalAutoshiftConfiguration",
    ] {
        assert!(
            !is_recognized(misspelled),
            "expected {misspelled:?} to stay unrecognised, it is recognised"
        );
    }

    // The account's setting is identified by the ACCOUNT and the REGION whose it is — the
    // update takes no identifier at all — and publishes exactly those two.
    assert_eq!(
        published_attribute_names(NOTIFICATION_STATUS),
        &["AccountId", "Region"],
        "expected the account and the Region to be what the setting publishes, got {:?}",
        published_attribute_names(NOTIFICATION_STATUS)
    );
    assert_eq!(
        primary_identifier::properties(NOTIFICATION_STATUS),
        vec!["AccountId".to_string(), "Region".to_string()],
        "expected the account and the Region to be the setting's identity, got {:?}",
        primary_identifier::properties(NOTIFICATION_STATUS)
    );

    // A zonal autoshift configuration is identified by the managed resource it is FOR, which
    // its declaration states and which every call of that service on one takes; it publishes
    // no attribute of its own.
    assert_eq!(
        primary_identifier::properties(ZONAL_AUTOSHIFT_CONFIGURATION),
        vec!["ResourceIdentifier".to_string()],
        "expected the managed resource to be the configuration's identity, got {:?}",
        primary_identifier::properties(ZONAL_AUTOSHIFT_CONFIGURATION)
    );
    assert_eq!(
        name_property_candidates(ZONAL_AUTOSHIFT_CONFIGURATION)
            .first()
            .map(String::as_str),
        Some("ResourceIdentifier"),
        "expected the physical id to be read from the declared identifier, got {:?}",
        name_property_candidates(ZONAL_AUTOSHIFT_CONFIGURATION)
    );
    assert!(
        published_attribute_names(ZONAL_AUTOSHIFT_CONFIGURATION).is_empty(),
        "expected the configuration to publish no attribute, got {:?}",
        published_attribute_names(ZONAL_AUTOSHIFT_CONFIGURATION)
    );
}

/// The value sets the two types' schemas state for their status properties: the account's
/// setting admits the OPTED-IN value alone — the resource IS that opt-in, and its deletion is
/// what puts the un-opted-in value back — while a configuration's status admits both, a
/// resource whose practice runs are configured with autoshift disabled being a state ARC holds.
#[test]
fn the_status_sets_the_two_schemas_state() {
    assert_eq!(
        ARC_OBSERVER_NOTIFICATION_STATUS_VALUES,
        &["ENABLED"],
        "expected the account's setting to admit the opted-in value alone, got {:?}",
        ARC_OBSERVER_NOTIFICATION_STATUS_VALUES
    );
    assert_eq!(
        ARC_ZONAL_AUTOSHIFT_STATUS_VALUES,
        &["ENABLED", "DISABLED"],
        "expected a configuration's status to admit both values, got {:?}",
        ARC_ZONAL_AUTOSHIFT_STATUS_VALUES
    );
}
