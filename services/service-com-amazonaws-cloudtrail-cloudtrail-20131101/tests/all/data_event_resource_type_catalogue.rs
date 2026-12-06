// SPDX-License-Identifier: CC0-1.0

//! WHICH resource types a `resources.type` condition may name: the catalogue an advanced
//! event selector's resource condition is held to.
//!
//! The model does not enumerate the values — the doc for `AdvancedFieldSelector$Field`
//! (`smithy_query(query="doc", shape="AdvancedFieldSelector", member="Field")`) only refers
//! the reader to the `AdvancedFieldSelector` page of the CloudTrail API Reference — so the
//! value set is a service-side rule: `resources.type` may name any resource type CloudTrail
//! logs DATA events for, and only a type outside that documented set is refused.
//!
//! What this suite pins is that the rule is the documented SET and not a selection of it:
//!
//! * a documented data-event resource type is applied on a trail, echoed back, read back by
//!   `GetEventSelectors` and still applied once the trail is logging — including every type
//!   a data plane of this emulator publishes its own records under, read from the crate that
//!   publishes it rather than from a copy here;
//! * the same holds on an event data store, which stores the same shape through
//!   `CreateEventDataStore`;
//! * a value OUTSIDE that set is still refused with `InvalidEventSelectorsException`
//!   (HTTP 400) and the fixed sentence CloudTrail words that class in, and such a refusal
//!   applies nothing.
//!
//! The sibling `advanced_event_selector_rules` suite covers the other rules a selector set
//! is held to; this one is about the resource-type value alone.

use serde_json::{json, Value};

use service_com_amazonaws_cloudtrail_cloudtrail_20131101::state::advanced_event_selectors::{
    ADVANCED_DATA_RESOURCE_TYPES, DATA_EVENT_CATEGORY,
};

use crate::emulator::{Emulator, HOME_REGION};

/// The status CloudTrail answers its client errors with.
const CLIENT_ERROR_STATUS: u16 = 400;

/// The error the model declares for a selector set the service will not install
/// (`smithy_query(query="operation", operation="PutEventSelectors")`).
const INVALID_EVENT_SELECTORS: &str = "InvalidEventSelectorsException";

/// How CloudTrail words a `resources.type` value outside the resource types data events are
/// logged for: entirely fixed text, naming the field whose value set was broken.
const RESOURCES_TYPE_NOT_VALID: &str = "The resources.type field value is not valid.";

/// The field every advanced event selector states its category on.
const CATEGORY_FIELD: &str = "eventCategory";

/// The resource type a Step Functions ACTIVITY is named by in a `resources.type` condition,
/// from the same API Reference page the model's `AdvancedFieldSelector$Field` doc refers to:
/// the type whose data events are the activity data-plane calls (`GetActivityTask` and the
/// task-outcome calls). The sibling type of the same service — the state machine — is read
/// below from the crate that publishes those records.
const ACTIVITY_RESOURCE_TYPE: &str = "AWS::StepFunctions::Activity";

/// A field selector on `field` under `Equals` of `values`.
fn equals(field: &str, values: &[&str]) -> Value {
    json!({"Field": field, "Equals": values})
}

/// A data-event selector named `name` selecting `resource_type`, narrowed to `arns`.
fn data_selector(name: &str, resource_type: &str, arns: &[&str]) -> Value {
    json!([{
        "Name": name,
        "FieldSelectors": [
            equals(CATEGORY_FIELD, &[DATA_EVENT_CATEGORY]),
            equals("resources.type", &[resource_type]),
            equals("resources.ARN", arns),
        ],
    }])
}

/// A trail named `trail`, created through the API so what a later read reports is what the
/// service stored.
async fn trail(emulator: &Emulator, trail: &str) {
    emulator
        .call(
            "CreateTrail",
            &json!({"Name": trail, "S3BucketName": format!("{trail}-bucket")}),
        )
        .await
        .expect_ok("CreateTrail");
}

/// The `AdvancedEventSelectors` `GetEventSelectors` reports for `trail`.
async fn read_selectors(emulator: &Emulator, trail: &str, case: &str) -> Value {
    let reply = emulator
        .call("GetEventSelectors", &json!({"TrailName": trail}))
        .await;
    reply
        .expect_ok(&format!("GetEventSelectors after {case}"))
        .get("AdvancedEventSelectors")
        .cloned()
        .unwrap_or(Value::Null)
}

/// (resource type, the ARNs a condition on that type narrows to) for the documented types
/// this suite applies: the Step Functions ACTIVITY type, its sibling state-machine type and
/// the event-bus type as the crates that publish those records spell them, and two entries
/// of the catalogue no data plane here publishes — so the rows differ along the service, the
/// ARN form and how many ARNs the condition carries.
fn documented_rows() -> Vec<(&'static str, Vec<String>)> {
    vec![
        (
            ACTIVITY_RESOURCE_TYPE,
            vec![
                engine::emulator_arn("states", HOME_REGION, "activity:audited-activity"),
                engine::emulator_arn("states", HOME_REGION, "activity:second-activity"),
            ],
        ),
        (
            service_com_amazonaws_sfn_awsstepfunctions::service::data_events::STATE_MACHINE_RESOURCE_TYPE,
            vec![engine::emulator_arn(
                "states",
                HOME_REGION,
                "stateMachine:audited-machine",
            )],
        ),
        (
            service_com_amazonaws_eventbridge_awsevents::state::cloudtrail_data_events::EVENT_BUS_RESOURCE_TYPE,
            vec![engine::emulator_arn("events", HOME_REGION, "event-bus/default")],
        ),
        (
            "AWS::SWF::Domain",
            vec![engine::emulator_arn("swf", HOME_REGION, "/domain/audited")],
        ),
        (
            "AWS::XRay::Trace",
            vec![engine::emulator_arn("xray", HOME_REGION, "trace/1-00000000-000000000000000000000000")],
        ),
    ]
}

/// RULE: a `resources.type` condition naming a resource type CloudTrail logs data events for
/// is applied on a trail, echoed back, read back verbatim, and holds while the trail logs.
#[tokio::test]
async fn a_documented_data_event_resource_type_is_applied_on_a_trail_and_read_back() {
    let emulator = Emulator::new();
    let name = "documented-resource-types";
    trail(&emulator, name).await;

    for (resource_type, arns) in documented_rows() {
        let case = format!("a data-event selector naming {resource_type}");
        assert!(
            ADVANCED_DATA_RESOURCE_TYPES.contains(&resource_type),
            "case {case:?}: the catalogue must carry every documented data-event resource \
             type, and it does not carry this one"
        );

        let borrowed: Vec<&str> = arns.iter().map(String::as_str).collect();
        let selectors = data_selector("one-resource-type", resource_type, &borrowed);
        let reply = emulator
            .call(
                "PutEventSelectors",
                &json!({"TrailName": name, "AdvancedEventSelectors": selectors}),
            )
            .await;
        let applied = reply.expect_ok(&case).clone();
        assert_eq!(
            applied.get("AdvancedEventSelectors"),
            Some(&selectors),
            "case {case:?}: expected the submitted set echoed back, got {applied:?}"
        );
        let trail_arn =
            service_com_amazonaws_cloudtrail_cloudtrail_20131101::state::trail_arn(
                HOME_REGION, name,
            );
        assert_eq!(
            applied.get("TrailARN").and_then(Value::as_str),
            Some(trail_arn.as_str()),
            "case {case:?}: expected the trail's ARN beside the applied set, got {applied:?}"
        );
        assert_eq!(
            read_selectors(&emulator, name, &case).await,
            selectors,
            "case {case:?}: expected the applied set read back verbatim"
        );
    }

    // The trail a documented type was applied on logs, and keeps the set it carried: the
    // last row's selector is what a logging trail reports.
    let (last_type, last_arns) = documented_rows().pop().expect("a row per documented type");
    let borrowed: Vec<&str> = last_arns.iter().map(String::as_str).collect();
    let selectors = data_selector("one-resource-type", last_type, &borrowed);
    emulator
        .call("StartLogging", &json!({"Name": name}))
        .await
        .expect_ok("StartLogging");
    let status = emulator
        .call("GetTrailStatus", &json!({"Name": name}))
        .await;
    let status = status.expect_ok("GetTrailStatus after StartLogging").clone();
    assert_eq!(
        status.get("IsLogging").and_then(Value::as_bool),
        Some(true),
        "case a trail carrying a data-event selector: expected IsLogging true, got {status:?}"
    );
    assert_eq!(
        read_selectors(&emulator, name, "StartLogging").await,
        selectors,
        "case a trail carrying a data-event selector: logging must not change the set"
    );
}

/// RULE: the same documented resource type is admitted wherever an advanced selector set is
/// stored — an event data store carries the same shape as a trail.
#[tokio::test]
async fn a_documented_data_event_resource_type_is_admitted_on_an_event_data_store() {
    let emulator = Emulator::new();
    let arn = engine::emulator_arn("states", HOME_REGION, "activity:audited-activity");
    let selectors = data_selector("activity-data-events", ACTIVITY_RESOURCE_TYPE, &[&arn]);

    let created = emulator
        .call(
            "CreateEventDataStore",
            &json!({"Name": "activity-store", "AdvancedEventSelectors": selectors}),
        )
        .await;
    let case = "an event data store selecting the activity resource type";
    let created = created.expect_ok(case).clone();
    assert_eq!(
        created.get("AdvancedEventSelectors"),
        Some(&selectors),
        "case {case:?}: expected the submitted set echoed back, got {created:?}"
    );
    let identifier = created
        .get("EventDataStoreArn")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let read = emulator
        .call("GetEventDataStore", &json!({"EventDataStore": identifier}))
        .await;
    assert_eq!(
        read.expect_ok(case).get("AdvancedEventSelectors"),
        Some(&selectors),
        "case {case:?}: expected the stored set read back verbatim, got {:?}",
        read.body
    );
}

/// RULE: a `resources.type` value outside the documented set is refused with
/// `InvalidEventSelectorsException` (HTTP 400) and that class's fixed sentence, and the
/// refusal applies nothing.
///
/// The rows are NEAR MISSES of a documented type — the same service in another spelling, a
/// resource of a service with no data events, a type of no service at all — so what they pin
/// is that the catalogue is matched as a set of values rather than by resemblance.
#[tokio::test]
async fn a_resource_type_outside_the_documented_set_is_still_refused() {
    let emulator = Emulator::new();
    let name = "undocumented-resource-types";
    trail(&emulator, name).await;

    // The set a refusal must leave in place.
    let arn = engine::emulator_arn("states", HOME_REGION, "activity:audited-activity");
    let applied = data_selector("activity-data-events", ACTIVITY_RESOURCE_TYPE, &[&arn]);
    emulator
        .call(
            "PutEventSelectors",
            &json!({"TrailName": name, "AdvancedEventSelectors": applied}),
        )
        .await
        .expect_ok("PutEventSelectors: the applied set");

    for resource_type in [
        // The activity type pluralised, mis-cased, and under the API's own namespace
        // rather than the service's CloudFormation one.
        "AWS::StepFunctions::Activities",
        "AWS::StepFunctions::activity",
        "AWS::States::Activity",
        // A resource of a service that logs data events, but not a type among them.
        "AWS::StepFunctions::Execution",
        // A type of no service at all.
        "AWS::Sim2Real::Nonexistent",
    ] {
        let case = format!("a data-event selector naming {resource_type}");
        assert!(
            !ADVANCED_DATA_RESOURCE_TYPES.contains(&resource_type),
            "case {case:?}: this value is outside the documented set, so the catalogue \
             must not carry it"
        );
        let reply = emulator
            .call(
                "PutEventSelectors",
                &json!({
                    "TrailName": name,
                    "AdvancedEventSelectors": data_selector("refused", resource_type, &[&arn]),
                }),
            )
            .await;
        reply.expect_error(&case, CLIENT_ERROR_STATUS, INVALID_EVENT_SELECTORS);
        assert_eq!(
            reply.message(),
            RESOURCES_TYPE_NOT_VALID,
            "case {case:?}: expected the fixed sentence {RESOURCES_TYPE_NOT_VALID:?}, got {:?}",
            reply.body
        );
        assert_eq!(
            read_selectors(&emulator, name, &case).await,
            applied,
            "case {case:?}: a refused request must leave the applied selectors untouched"
        );
    }
}
