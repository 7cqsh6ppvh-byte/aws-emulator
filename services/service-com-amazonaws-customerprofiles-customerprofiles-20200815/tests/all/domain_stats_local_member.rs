// SPDX-License-Identifier: CC0-1.0

//! The local declaration of `DomainStats`, pinned against the model itself.
//!
//! AWS answers `GetDomain` with `Stats.PendingIngestionObjectCount`, which the published
//! model snapshot does not declare, so this crate declares the shape from the overlay model
//! `smithy-model/local-additions.json` instead of editing the snapshot (see
//! `smithy-model/LOCAL-ADDITIONS.md` and `src/ops/types/domain_stats_types.rs`).
//!
//! The rules under test:
//!
//! 1. The overlay restates the snapshot's own `DomainStats` IN FULL — every member the
//!    snapshot declares, against the same target and the same traits — and adds exactly one
//!    member the snapshot declares nowhere. A refreshed snapshot that declares that member,
//!    adds one the overlay does not restate, or changes a target or default fails here
//!    rather than silently narrowing what the service reports.
//! 2. Every other shape the overlay restates is declared as the snapshot declares it.
//! 3. The whole member set reaches the wire: a `GetDomain` body carries all five counters.
//!
//! The behaviour the counter itself follows is in `tests/all/pending_ingestion_objects.rs`.

use serde_json::{Map, Value};

use crate::domain_profile_lifecycle::Emulator;

/// The published model snapshot this crate is generated from, embedded at compile time so
/// the local declaration is checked against the model rather than against a copy of it.
const SNAPSHOT: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/smithy-model/com-amazonaws-customerprofiles-customerprofiles-20200815.json"
));

/// The overlay model the local `DomainStats` declaration is generated from, embedded for the
/// same reason: what it restates of the snapshot must still match it.
const OVERLAY: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/smithy-model/local-additions.json"
));

/// The shape the local declaration is of.
const STATS_SHAPE: &str = "com.amazonaws.customerprofiles#DomainStats";

/// The member this crate declares locally, which the snapshot does not.
const LOCAL_MEMBER: &str = "PendingIngestionObjectCount";

/// The shapes of one model file, by shape id.
fn shapes(model: &str) -> Map<String, Value> {
    serde_json::from_str::<Value>(model)
        .expect("a model this crate is generated from parses")
        .get("shapes")
        .and_then(Value::as_object)
        .cloned()
        .expect("a model declares shapes")
}

/// One structure's members, by member name.
fn members(shapes: &Map<String, Value>, shape: &str) -> Map<String, Value> {
    shapes
        .get(shape)
        .and_then(|declared| declared.get("members"))
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_else(|| panic!("{shape} is declared as a structure with members"))
}

/// One declaration with its documentation dropped, at the shape and at each member: the
/// overlay restates what the WIRE is made of, not the prose around it.
fn without_docs(declared: &Value) -> Value {
    let mut declared = declared.clone();
    if let Some(object) = declared.as_object_mut() {
        if let Some(traits) = object.get_mut("traits").and_then(Value::as_object_mut) {
            traits.remove("smithy.api#documentation");
            if traits.is_empty() {
                object.remove("traits");
            }
        }
        if let Some(members) = object.get_mut("members").and_then(Value::as_object_mut) {
            let restated: Vec<(String, Value)> = members
                .iter()
                .map(|(name, member)| (name.clone(), without_docs(member)))
                .collect();
            for (name, member) in restated {
                members.insert(name, member);
            }
        }
    }
    declared
}

/// The overlay restates the snapshot's `DomainStats` in full and adds exactly the one member
/// the snapshot declares nowhere.
#[test]
fn the_overlay_restates_the_snapshot_and_adds_one_member() {
    let snapshot = shapes(SNAPSHOT);
    let overlay = shapes(OVERLAY);

    let modelled = members(&snapshot, STATS_SHAPE);
    let local = members(&overlay, STATS_SHAPE);

    assert!(
        !modelled.contains_key(LOCAL_MEMBER),
        "case \"the snapshot\": {LOCAL_MEMBER} is declared by the snapshot now, so the local \
         declaration should give way to the modelled shape: {modelled:?}"
    );

    for (name, member) in &modelled {
        let restated = local
            .get(name)
            .unwrap_or_else(|| panic!("case {name:?}: the overlay must restate every member the snapshot declares, got {local:?}"));
        assert_eq!(
            without_docs(restated),
            without_docs(member),
            "case {name:?}: expected the overlay to restate the snapshot's declaration"
        );
    }

    let added: Vec<&String> = local
        .keys()
        .filter(|name| !modelled.contains_key(name.as_str()))
        .collect();
    assert_eq!(
        added,
        vec![&LOCAL_MEMBER.to_string()],
        "case \"the overlay\": expected it to add only {LOCAL_MEMBER}, got {added:?}"
    );
}

/// Every other shape the overlay restates is declared as the snapshot declares it — so the
/// local declaration cannot drift from the model it stands in for.
#[test]
fn every_other_shape_the_overlay_restates_matches_the_snapshot() {
    let snapshot = shapes(SNAPSHOT);
    let overlay = shapes(OVERLAY);

    let restated: Vec<&String> = overlay.keys().filter(|id| *id != STATS_SHAPE).collect();
    assert!(
        !restated.is_empty(),
        "case \"the overlay\": expected it to restate the shape the members target"
    );
    for id in restated {
        let modelled = snapshot
            .get(id)
            .unwrap_or_else(|| panic!("case {id:?}: the overlay restates a shape the snapshot does not declare"));
        assert_eq!(
            without_docs(&overlay[id]),
            without_docs(modelled),
            "case {id:?}: expected the overlay's declaration to match the snapshot's"
        );
    }
}

/// The whole declared member set reaches the wire: a `GetDomain` body carries every counter,
/// the local one included, as a number.
#[tokio::test]
async fn a_get_domain_body_carries_every_declared_counter() {
    let emulator = Emulator::new();
    emulator.create_domain("statsmembers", 90).await;

    let (status, body) = emulator.send("GET", "/domains/statsmembers", None).await;
    assert_eq!(status, 200, "GetDomain: expected 200, got {status} {body:?}");

    let declared = members(&shapes(OVERLAY), STATS_SHAPE);
    for name in declared.keys() {
        let reported = body.pointer(&format!("/Stats/{name}"));
        assert!(
            reported.is_some_and(Value::is_number),
            "case {name:?}: expected Stats.{name} to be reported as a number, got \
             {reported:?} in {body:?}"
        );
    }
}
