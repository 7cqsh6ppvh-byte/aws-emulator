// SPDX-License-Identifier: CC0-1.0

//! Which timestamp members of this model declare the `date-time` form, re-derived from
//! the model file rather than trusted.
//!
//! The rule under test: a timestamp member whose model declares
//! `@timestampFormat("date-time")` is read from, and written to, this service's restJson1
//! wire as an RFC 3339 / ISO 8601 date-time STRING, never as the epoch-seconds NUMBER the
//! protocol defaults to. The correction is applied at the protocol seam over the members
//! [`service_com_amazonaws_medialive_medialive::service::date_time_wire::DATE_TIME_MEMBERS`]
//! names, and that list is a hand transcription of the model — so this suite recomputes it
//! from `smithy-model/com-amazonaws-medialive-medialive.json` and fails when the two differ.
//!
//! A member the list misses keeps the protocol's epoch number; a member it names that the
//! model declares another form on would be rewritten into a form the model does not
//! declare. Both are failures here, so the list cannot drift from the model a refresh
//! writes.

use std::collections::BTreeSet;

use serde_json::Value;

use service_com_amazonaws_medialive_medialive::service::date_time_wire::DATE_TIME_MEMBERS;

/// The Smithy trait that names a timestamp's wire form, and the value that names the
/// RFC 3339 / ISO 8601 one.
const TIMESTAMP_FORMAT: &str = "smithy.api#timestampFormat";
const DATE_TIME: &str = "date-time";

/// The model this service is rendered from, embedded at COMPILE time from the copy the
/// crate ships, so the derivation reads the same file the generated types were rendered
/// from and the suite touches no file at run time.
const MODEL: &str = include_str!("../../smithy-model/com-amazonaws-medialive-medialive.json");

/// The model this service is rendered from, parsed.
fn model() -> Value {
    serde_json::from_str(MODEL)
        .unwrap_or_else(|error| panic!("expected the shipped model to be Smithy JSON: {error}"))
}

/// The `smithy.api#timestampFormat` a shape or member declares, if any.
fn declared_format(node: &Value) -> Option<&str> {
    node.get("traits")?.get(TIMESTAMP_FORMAT)?.as_str()
}

/// Every member of the model that declares the `date-time` form — on the member itself or
/// on the timestamp shape it targets — by its absolute member id.
fn date_time_members(model: &Value) -> BTreeSet<String> {
    let shapes = model["shapes"]
        .as_object()
        .unwrap_or_else(|| panic!("expected the model to carry a shapes object"));
    let mut found = BTreeSet::new();
    for (shape_id, shape) in shapes {
        let Some(members) = shape.get("members").and_then(Value::as_object) else {
            continue;
        };
        for (member_name, member) in members {
            let target = member.get("target").and_then(Value::as_str).unwrap_or("");
            let target_shape = shapes.get(target);
            let is_timestamp = target_shape
                .and_then(|shape| shape.get("type"))
                .and_then(Value::as_str)
                == Some("timestamp");
            if !is_timestamp {
                continue;
            }
            let format = declared_format(member).or_else(|| declared_format(target_shape?));
            if format == Some(DATE_TIME) {
                found.insert(format!("{shape_id}${member_name}"));
            }
        }
    }
    found
}

/// Rule: the protocol correction is applied to exactly the members whose model declares
/// the `date-time` form — no fewer (one left out would go out as an epoch number) and no
/// more (one named that declares another form would be rewritten into a form the model
/// does not declare).
#[test]
fn the_service_names_exactly_the_date_time_members_its_model_declares() {
    let model = model();
    let declared = date_time_members(&model);
    let named: BTreeSet<String> = DATE_TIME_MEMBERS.iter().map(|id| (*id).to_string()).collect();

    assert!(
        !declared.is_empty(),
        "expected the model to declare date-time timestamp members, found none — the \
         derivation above no longer matches the model's shape"
    );

    let missing: Vec<&String> = declared.difference(&named).collect();
    let extra: Vec<&String> = named.difference(&declared).collect();
    assert!(
        missing.is_empty() && extra.is_empty(),
        "expected DATE_TIME_MEMBERS to be exactly the model's date-time members; \
         missing {} ({missing:#?}), named but not declared {} ({extra:#?})",
        missing.len(),
        extra.len()
    );
}

/// Rule: the one timestamp member of this model that declares NO format is not corrected,
/// so it keeps the form the protocol gives it.
///
/// `__timestamp` is the model's format-less timestamp shape, and a member targeting it must
/// not appear in the corrected set — this is what makes the selective form of the correction
/// necessary rather than the blanket one.
#[test]
fn a_format_less_timestamp_member_is_left_to_the_protocol() {
    let model = model();
    let shapes = model["shapes"]
        .as_object()
        .unwrap_or_else(|| panic!("expected the model to carry a shapes object"));
    let named: BTreeSet<&str> = DATE_TIME_MEMBERS.iter().copied().collect();

    let mut format_less = 0usize;
    for (shape_id, shape) in shapes {
        let Some(members) = shape.get("members").and_then(Value::as_object) else {
            continue;
        };
        for (member_name, member) in members {
            let target = member.get("target").and_then(Value::as_str).unwrap_or("");
            let Some(target_shape) = shapes.get(target) else {
                continue;
            };
            if target_shape.get("type").and_then(Value::as_str) != Some("timestamp") {
                continue;
            }
            if declared_format(member).or_else(|| declared_format(target_shape)).is_some() {
                continue;
            }
            format_less += 1;
            let id = format!("{shape_id}${member_name}");
            assert!(
                !named.contains(id.as_str()),
                "case {id:?}: a member whose model declares no timestamp format must keep \
                 the protocol's own form, but it is named in DATE_TIME_MEMBERS"
            );
        }
    }

    assert!(
        format_less > 0,
        "expected this model to carry at least one format-less timestamp member, which is \
         why the correction is selective; found none"
    );
}
