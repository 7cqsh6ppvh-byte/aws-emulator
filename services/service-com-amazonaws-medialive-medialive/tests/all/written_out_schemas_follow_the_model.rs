// SPDX-License-Identifier: CC0-1.0

//! Every structure whose schema this crate writes out by hand, checked member for member
//! against the model the crate ships.
//!
//! The rule under test: a structure the service answers with declares exactly the members
//! its model shape declares, each under the wire name the model gives it
//! (`@jsonName`), and a member whose model target declares
//! `@timestampFormat("date-time")` carries that format on its own member schema — which
//! is what keeps the instant on the wire as an RFC 3339 string instead of the
//! epoch-seconds number the protocol defaults to.
//!
//! Why this needs its own suite: for most shapes the derive
//! (`#[smithy_macros::smithy(shape = …)]`) enforces the rule at COMPILE time, refusing a
//! field the model does not declare. The shapes listed here have their schema written out
//! instead, because the vendored codegen cannot express `date-time`
//! (`service::date_time_wire`), and a written-out schema is checked by nothing: a model
//! refresh that adds, renames or re-targets a member of one of these shapes still
//! compiles, and the service then serves a member list the model does not declare. This
//! suite re-derives the expectation from
//! `smithy-model/com-amazonaws-medialive-medialive.json` so that refresh fails here
//! instead.
//!
//! The rows span the class rather than one shape: every written-out shape of this
//! service — the five response families (signal map, eventbridge rule template and its
//! group, cloudwatch alarm template and its group), each through every operation that
//! answers with it, the four summary shapes a listing reports, the three alert shapes and
//! the thumbnail.
//!
//! What is deliberately NOT asserted is the member ORDER: a member's index is internal to
//! the shape's own codec (the JSON protocol reads a member by its wire name), and the
//! order the codegen indexes members in depends on how the model file is parsed. The
//! indices are checked for being a complete, duplicate-free `0..n` instead.

use std::collections::{BTreeMap, BTreeSet};

use aws_smithy_schema::traits::TimestampFormat;
use aws_smithy_schema::{Schema, ShapeType};
use serde_json::Value;
use service_com_amazonaws_medialive_medialive::ops::types::{
    CHANNEL_ALERT_SCHEMA, CLOUD_WATCH_ALARM_TEMPLATE_GROUP_SUMMARY_SCHEMA,
    CLOUD_WATCH_ALARM_TEMPLATE_SUMMARY_SCHEMA, CLUSTER_ALERT_SCHEMA,
    CREATE_CLOUD_WATCH_ALARM_TEMPLATE_GROUP_OUTPUT_SCHEMA,
    CREATE_CLOUD_WATCH_ALARM_TEMPLATE_OUTPUT_SCHEMA,
    CREATE_EVENT_BRIDGE_RULE_TEMPLATE_GROUP_OUTPUT_SCHEMA,
    CREATE_EVENT_BRIDGE_RULE_TEMPLATE_OUTPUT_SCHEMA, CREATE_SIGNAL_MAP_OUTPUT_SCHEMA,
    EVENT_BRIDGE_RULE_TEMPLATE_GROUP_SUMMARY_SCHEMA, EVENT_BRIDGE_RULE_TEMPLATE_SUMMARY_SCHEMA,
    GET_CLOUD_WATCH_ALARM_TEMPLATE_GROUP_OUTPUT_SCHEMA, GET_CLOUD_WATCH_ALARM_TEMPLATE_OUTPUT_SCHEMA,
    GET_EVENT_BRIDGE_RULE_TEMPLATE_GROUP_OUTPUT_SCHEMA, GET_EVENT_BRIDGE_RULE_TEMPLATE_OUTPUT_SCHEMA,
    GET_SIGNAL_MAP_OUTPUT_SCHEMA, MULTIPLEX_ALERT_SCHEMA, SIGNAL_MAP_SUMMARY_SCHEMA,
    START_DELETE_MONITOR_DEPLOYMENT_OUTPUT_SCHEMA, START_MONITOR_DEPLOYMENT_OUTPUT_SCHEMA,
    START_UPDATE_SIGNAL_MAP_OUTPUT_SCHEMA, THUMBNAIL_SCHEMA,
    UPDATE_CLOUD_WATCH_ALARM_TEMPLATE_GROUP_OUTPUT_SCHEMA,
    UPDATE_CLOUD_WATCH_ALARM_TEMPLATE_OUTPUT_SCHEMA,
    UPDATE_EVENT_BRIDGE_RULE_TEMPLATE_GROUP_OUTPUT_SCHEMA,
    UPDATE_EVENT_BRIDGE_RULE_TEMPLATE_OUTPUT_SCHEMA,
};

/// This service's Smithy namespace, as its model spells it.
const NAMESPACE: &str = "com.amazonaws.medialive";

/// The Smithy traits this suite reads off a member, and the timestamp-format value that
/// names the RFC 3339 / ISO 8601 form.
const TIMESTAMP_FORMAT: &str = "smithy.api#timestampFormat";
const JSON_NAME: &str = "smithy.api#jsonName";
const DATE_TIME: &str = "date-time";

/// The model this service is rendered from, embedded at COMPILE time from the copy the
/// crate ships, so the expectation is derived from the same file the types were rendered
/// against and the suite touches no file at run time.
const MODEL: &str = include_str!("../../smithy-model/com-amazonaws-medialive-medialive.json");

/// One member, as the model declares it.
#[derive(Debug)]
struct ModelMember {
    /// The `@jsonName` the model gives the member, if it gives one.
    json_name: Option<String>,
    /// Whether the member targets a `timestamp` shape at all.
    timestamp: bool,
    /// Whether that timestamp declares the `date-time` form, on the member or on the
    /// shape it targets.
    date_time: bool,
}

/// Every shape whose schema this crate writes out by hand, by the local name of the model
/// shape it stands for.
fn written_out() -> Vec<(&'static str, &'static Schema)> {
    vec![
        // The five response families, each through every operation that answers with it.
        ("CreateSignalMapResponse", CREATE_SIGNAL_MAP_OUTPUT_SCHEMA),
        ("GetSignalMapResponse", GET_SIGNAL_MAP_OUTPUT_SCHEMA),
        (
            "StartUpdateSignalMapResponse",
            START_UPDATE_SIGNAL_MAP_OUTPUT_SCHEMA,
        ),
        (
            "StartMonitorDeploymentResponse",
            START_MONITOR_DEPLOYMENT_OUTPUT_SCHEMA,
        ),
        (
            "StartDeleteMonitorDeploymentResponse",
            START_DELETE_MONITOR_DEPLOYMENT_OUTPUT_SCHEMA,
        ),
        (
            "CreateEventBridgeRuleTemplateResponse",
            CREATE_EVENT_BRIDGE_RULE_TEMPLATE_OUTPUT_SCHEMA,
        ),
        (
            "GetEventBridgeRuleTemplateResponse",
            GET_EVENT_BRIDGE_RULE_TEMPLATE_OUTPUT_SCHEMA,
        ),
        (
            "UpdateEventBridgeRuleTemplateResponse",
            UPDATE_EVENT_BRIDGE_RULE_TEMPLATE_OUTPUT_SCHEMA,
        ),
        (
            "CreateEventBridgeRuleTemplateGroupResponse",
            CREATE_EVENT_BRIDGE_RULE_TEMPLATE_GROUP_OUTPUT_SCHEMA,
        ),
        (
            "GetEventBridgeRuleTemplateGroupResponse",
            GET_EVENT_BRIDGE_RULE_TEMPLATE_GROUP_OUTPUT_SCHEMA,
        ),
        (
            "UpdateEventBridgeRuleTemplateGroupResponse",
            UPDATE_EVENT_BRIDGE_RULE_TEMPLATE_GROUP_OUTPUT_SCHEMA,
        ),
        (
            "CreateCloudWatchAlarmTemplateResponse",
            CREATE_CLOUD_WATCH_ALARM_TEMPLATE_OUTPUT_SCHEMA,
        ),
        (
            "GetCloudWatchAlarmTemplateResponse",
            GET_CLOUD_WATCH_ALARM_TEMPLATE_OUTPUT_SCHEMA,
        ),
        (
            "UpdateCloudWatchAlarmTemplateResponse",
            UPDATE_CLOUD_WATCH_ALARM_TEMPLATE_OUTPUT_SCHEMA,
        ),
        (
            "CreateCloudWatchAlarmTemplateGroupResponse",
            CREATE_CLOUD_WATCH_ALARM_TEMPLATE_GROUP_OUTPUT_SCHEMA,
        ),
        (
            "GetCloudWatchAlarmTemplateGroupResponse",
            GET_CLOUD_WATCH_ALARM_TEMPLATE_GROUP_OUTPUT_SCHEMA,
        ),
        (
            "UpdateCloudWatchAlarmTemplateGroupResponse",
            UPDATE_CLOUD_WATCH_ALARM_TEMPLATE_GROUP_OUTPUT_SCHEMA,
        ),
        // The summary shapes a listing reports.
        ("SignalMapSummary", SIGNAL_MAP_SUMMARY_SCHEMA),
        (
            "EventBridgeRuleTemplateSummary",
            EVENT_BRIDGE_RULE_TEMPLATE_SUMMARY_SCHEMA,
        ),
        (
            "EventBridgeRuleTemplateGroupSummary",
            EVENT_BRIDGE_RULE_TEMPLATE_GROUP_SUMMARY_SCHEMA,
        ),
        (
            "CloudWatchAlarmTemplateSummary",
            CLOUD_WATCH_ALARM_TEMPLATE_SUMMARY_SCHEMA,
        ),
        (
            "CloudWatchAlarmTemplateGroupSummary",
            CLOUD_WATCH_ALARM_TEMPLATE_GROUP_SUMMARY_SCHEMA,
        ),
        // The alert shapes and the thumbnail.
        ("ChannelAlert", CHANNEL_ALERT_SCHEMA),
        ("ClusterAlert", CLUSTER_ALERT_SCHEMA),
        ("MultiplexAlert", MULTIPLEX_ALERT_SCHEMA),
        ("Thumbnail", THUMBNAIL_SCHEMA),
    ]
}

/// The model this service is rendered from, parsed.
fn model() -> Value {
    serde_json::from_str(MODEL)
        .unwrap_or_else(|error| panic!("expected the shipped model to be Smithy JSON: {error}"))
}

/// The `smithy.api#timestampFormat` a shape or member declares, if any.
fn declared_format(node: &Value) -> Option<&str> {
    node.get("traits")?.get(TIMESTAMP_FORMAT)?.as_str()
}

/// The members the model gives `<namespace>#<local>`, by member name.
fn model_members(model: &Value, local: &str) -> BTreeMap<String, ModelMember> {
    let shapes = model["shapes"]
        .as_object()
        .unwrap_or_else(|| panic!("expected the model to carry a shapes object"));
    let id = format!("{NAMESPACE}#{local}");
    let shape = shapes
        .get(&id)
        .unwrap_or_else(|| panic!("case {local:?}: the model declares no shape {id:?}"));
    let members = shape
        .get("members")
        .and_then(Value::as_object)
        .unwrap_or_else(|| panic!("case {local:?}: expected {id:?} to be a structure with members"));

    members
        .iter()
        .map(|(name, member)| {
            let target = member.get("target").and_then(Value::as_str).unwrap_or_default();
            let target_shape = shapes.get(target);
            let timestamp = target_shape
                .and_then(|shape| shape.get("type"))
                .and_then(Value::as_str)
                == Some("timestamp");
            let format = declared_format(member).or_else(|| declared_format(target_shape?));
            (
                name.clone(),
                ModelMember {
                    json_name: member
                        .get("traits")
                        .and_then(|traits| traits.get(JSON_NAME))
                        .and_then(Value::as_str)
                        .map(str::to_string),
                    timestamp,
                    date_time: timestamp && format == Some(DATE_TIME),
                },
            )
        })
        .collect()
}

/// Rule: a written-out schema declares exactly the members its model shape declares, each
/// under the model's wire name, and a `date-time` member carries that format.
#[test]
fn every_written_out_schema_declares_the_members_the_model_declares() {
    let model = model();
    let table = written_out();
    assert!(
        !table.is_empty(),
        "expected this service to write out at least one schema by hand"
    );

    for (local, schema) in table {
        let expected = model_members(&model, local);
        assert_eq!(
            schema.shape_id().shape_name(),
            local,
            "case {local:?}: expected the written-out schema to carry the shape id of the \
             shape it stands for, got {:?}",
            schema.shape_id().shape_name()
        );

        let mut seen: BTreeSet<String> = BTreeSet::new();
        let mut indices: BTreeSet<usize> = BTreeSet::new();
        for member in schema.members() {
            let name = member
                .member_name()
                .unwrap_or_else(|| panic!("case {local:?}: a member schema names no member"))
                .to_string();
            let Some(declared) = expected.get(&name) else {
                panic!(
                    "case {local:?}: the written-out schema declares a member {name:?} the \
                     model does not; the model declares {:?}",
                    expected.keys().collect::<Vec<_>>()
                )
            };

            assert_eq!(
                member.json_name().map(|json| json.value()),
                declared.json_name.as_deref(),
                "case {local:?} member {name:?}: expected the model's jsonName {:?}, got {:?}",
                declared.json_name,
                member.json_name().map(|json| json.value())
            );

            let format = member.timestamp_format().map(|format| format.format());
            if declared.date_time {
                assert!(
                    matches!(member.shape_type(), ShapeType::Timestamp),
                    "case {local:?} member {name:?}: expected a timestamp member, got {:?}",
                    member.shape_type()
                );
                assert!(
                    matches!(format, Some(TimestampFormat::DateTime)),
                    "case {local:?} member {name:?}: expected the date-time format the model \
                     declares, got {format:?} — the instant would go out as an epoch number"
                );
            } else {
                assert!(
                    format.is_none(),
                    "case {local:?} member {name:?}: expected no timestamp format, because the \
                     model declares none on it, got {format:?}"
                );
                assert!(
                    !declared.timestamp || matches!(member.shape_type(), ShapeType::Timestamp),
                    "case {local:?} member {name:?}: expected a timestamp member, got {:?}",
                    member.shape_type()
                );
            }

            assert!(
                seen.insert(name.clone()),
                "case {local:?}: member {name:?} is declared twice"
            );
            let index = member.member_index().unwrap_or_else(|| {
                panic!("case {local:?} member {name:?}: a member schema carries no index")
            });
            assert!(
                indices.insert(index),
                "case {local:?} member {name:?}: index {index} is used twice"
            );
        }

        let missing: Vec<&String> = expected.keys().filter(|name| !seen.contains(*name)).collect();
        assert!(
            missing.is_empty(),
            "case {local:?}: expected the written-out schema to declare every member the model \
             gives the shape; missing {} ({missing:?})",
            missing.len()
        );
        assert_eq!(
            indices.last().copied(),
            Some(expected.len() - 1),
            "case {local:?}: expected the member indices to be 0..{}, got {indices:?}",
            expected.len()
        );
    }
}

/// Rule: a shape is written out by hand only because the codegen cannot express the
/// `date-time` form, so every shape in the table above carries at least one member the
/// model declares that form on — a row that stops carrying one belongs back on the derive.
#[test]
fn every_written_out_shape_carries_a_date_time_member() {
    let model = model();
    for (local, _) in written_out() {
        let date_time: Vec<String> = model_members(&model, local)
            .into_iter()
            .filter(|(_, declared)| declared.date_time)
            .map(|(name, _)| name)
            .collect();
        assert!(
            !date_time.is_empty(),
            "case {local:?}: expected the shape to carry a date-time member, which is the \
             only reason its schema is written out instead of derived"
        );
    }
}
