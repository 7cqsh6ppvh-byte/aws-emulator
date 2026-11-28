// SPDX-License-Identifier: CC0-1.0

//! `approximateAssetCount`, the one member of this service's packaging-group projection
//! that the crate declares itself, end to end over HTTP — and that local declaration
//! checked against the upstream model.
//!
//! Every case drives real HTTP requests through the router the production binary builds,
//! so what is asserted is the wire behaviour a `mediapackage-vod` client sees. Each row
//! owns its own engine, so no row observes another's state.
//!
//! The rule under test, stated over every operation that projects a packaging group
//! rather than over one recorded response: a packaging-group projection carries
//! `approximateAssetCount`, COUNTED from the assets the group holds at answer time — so
//! the create, the two writes, the describe and the listing all report the same number,
//! and a deleted asset moves it down without any of them being told.
//!
//! The member is absent from the upstream model's `ConfigureLogsResponse` and
//! `CreatePackagingGroupResponse` and is declared by this crate from the overlay
//! `smithy-model/local-additions.json` (see `smithy-model/LOCAL-ADDITIONS.md`,
//! `src/ops/types/configure_logs_types.rs` and
//! `src/ops/types/create_packaging_group_types.rs`), so the last test pins that
//! declaration against the model itself: everything the overlay restates must still BE
//! what the model declares, and the only member it may add is this one, declared as the
//! model declares it on the describe projection. A refreshed model that declares the
//! member itself, drops a member the overlay restates, or changes a target or a
//! constraint fails there rather than silently changing what this service reports.

use serde_json::{json, Map, Value};
use smithy_server_runtime::MultiServiceRouter;

use super::packaging_lifecycle::{call, create_asset, create_group, router};

/// The upstream model this crate is generated from, embedded at compile time so the local
/// declaration is checked against the model rather than against a copy of it.
const MODEL: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/smithy-model/com-amazonaws-mediapackagevod-mediapackagevod.json"
));

/// The overlay model the two local output declarations are generated from, embedded for
/// the same reason: what it restates of the upstream model must still match it.
const OVERLAY: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/smithy-model/local-additions.json"
));

/// The two output shapes the overlay restates with the member the model lacks.
const RESTATED_OUTPUTS: &[&str] = &[
    "com.amazonaws.mediapackagevod#ConfigureLogsResponse",
    "com.amazonaws.mediapackagevod#CreatePackagingGroupResponse",
];

/// The shape whose declaration of that member the overlay copies: the one projection the
/// upstream model does declare it on.
const MODELLED_PROJECTION: &str = "com.amazonaws.mediapackagevod#DescribePackagingGroupResponse";

/// The member this crate declares locally on those two shapes, as the model spells a
/// member name.
const LOCAL_MEMBER: &str = "ApproximateAssetCount";

/// The same member as it appears on the wire (`smithy.api#jsonName`).
const WIRE_MEMBER: &str = "approximateAssetCount";

/// The `shapes` object of one model document.
fn model_shapes(model: &str) -> Value {
    let parsed: Value = serde_json::from_str(model).expect("a model document must be JSON");
    Value::Object(
        parsed["shapes"]
            .as_object()
            .expect("a model document must carry a shapes object")
            .clone(),
    )
}

/// `declaration` with every documentation trait dropped, recursively — and with a traits
/// object left empty by that dropped too, so a member the model documents and nothing
/// else compares equal to the same member restated with no traits at all.
///
/// Documentation is prose: the overlay restates what codegen READS — targets, types and
/// constraint traits — so comparing declarations has to ignore the one trait that carries
/// no behaviour.
fn without_docs(declaration: &Value) -> Value {
    match declaration {
        Value::Object(members) => Value::Object(
            members
                .iter()
                .filter(|(key, _)| key.as_str() != "smithy.api#documentation")
                .map(|(key, value)| (key.clone(), without_docs(value)))
                .filter(|(key, value)| {
                    key.as_str() != "traits" || !value.as_object().is_some_and(Map::is_empty)
                })
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.iter().map(without_docs).collect()),
        other => other.clone(),
    }
}

/// Assert that one packaging-group projection reports the member, carrying `expected`.
fn assert_asset_count(case: &str, operation: &str, projection: &Value, expected: i64) {
    let reported = projection.get(WIRE_MEMBER).cloned().unwrap_or(Value::Null);
    assert_eq!(
        reported.as_i64(),
        Some(expected),
        "case {case:?}: {operation} must report {WIRE_MEMBER} {expected}, got {reported} \
         in {projection}"
    );
}

/// Every projection of the stored group `id` other than the create's own answer: the two
/// writes that answer with the group, the describe, and the group's entry in the listing.
///
/// `UpdatePackagingGroup` is sent with no CDN authorization and `ConfigureLogs` with a log
/// subscription, so each call also writes the member it owns — the point being that
/// neither write disturbs a count it does not own.
async fn group_projections(
    router: &MultiServiceRouter,
    id: &str,
) -> Vec<(&'static str, Value)> {
    let mut projections = Vec::new();

    let (status, body) = call(router, "GET", &format!("/packaging_groups/{id}"), None).await;
    assert_eq!(
        status, 200,
        "DescribePackagingGroup {id}: got {status} with body {body}"
    );
    projections.push(("DescribePackagingGroup", body));

    let (status, body) = call(
        router,
        "PUT",
        &format!("/packaging_groups/{id}"),
        Some(json!({})),
    )
    .await;
    assert_eq!(
        status, 200,
        "UpdatePackagingGroup {id}: got {status} with body {body}"
    );
    projections.push(("UpdatePackagingGroup", body));

    let (status, body) = call(
        router,
        "PUT",
        &format!("/packaging_groups/{id}/configure_logs"),
        Some(json!({ "egressAccessLogs": { "logGroupName": "/aws/MediaPackage/vod-count" } })),
    )
    .await;
    assert_eq!(
        status, 200,
        "ConfigureLogs {id}: got {status} with body {body}"
    );
    projections.push(("ConfigureLogs", body));

    let (status, page) = call(router, "GET", "/packaging_groups", None).await;
    assert_eq!(
        status, 200,
        "ListPackagingGroups: got {status} with body {page}"
    );
    let entry = page["packagingGroups"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|group| group["id"].as_str() == Some(id))
        .unwrap_or_else(|| panic!("ListPackagingGroups must report {id}, got {page}"))
        .clone();
    projections.push(("ListPackagingGroups", entry));

    projections
}

/// Every operation that projects a packaging group reports the number of assets that
/// group holds, counted when the call is answered.
///
/// The rows differ along what the rule generalises over: how many assets the group holds
/// (none, one, more than one), and which operation projects it. A create answers before
/// any asset of the group can exist, so its own row is the empty group.
#[tokio::test]
async fn every_packaging_group_projection_reports_the_counted_asset_count() {
    for assets in [0_i64, 1, 2, 5] {
        let router = router();
        let group_id = format!("vod-count-{assets}");

        let created = create_group(&router, &group_id, Some(json!({ "env": "test" }))).await;
        assert_asset_count(
            &format!("a brand-new group, then {assets} assets"),
            "CreatePackagingGroup",
            &created,
            0,
        );

        for index in 0..assets {
            create_asset(&router, &format!("{group_id}-asset-{index}"), &group_id).await;
        }

        let case = format!("{assets} assets");
        for (operation, projection) in group_projections(&router, &group_id).await {
            assert_asset_count(&case, operation, &projection, assets);
        }

        // Counted at answer time rather than stored by the create: an asset removed
        // through its own operation moves every projection's count down by one, with no
        // write to the group at all.
        if assets > 0 {
            let (status, body) = call(
                &router,
                "DELETE",
                &format!("/assets/{group_id}-asset-0"),
                None,
            )
            .await;
            assert_eq!(
                status, 204,
                "case {case:?}: DeleteAsset must succeed, got {status} with body {body}"
            );
            let case = format!("{assets} assets, one of them deleted");
            for (operation, projection) in group_projections(&router, &group_id).await {
                assert_asset_count(&case, operation, &projection, assets - 1);
            }
        }
    }
}

/// The local declarations against the model: the overlay restates the model exactly, and
/// the only member it adds is the one the model declares on the describe projection and
/// not on these two.
#[test]
fn the_overlay_restates_the_model_exactly_but_for_the_member_it_adds() {
    let model = model_shapes(MODEL);
    let overlay = model_shapes(OVERLAY);
    let restated = overlay
        .as_object()
        .expect("the overlay carries a shapes object");

    // The member the overlay adds, exactly as the model declares it on the one projection
    // it is modelled on: the local declaration is a copy of that one, not a new member.
    let modelled_member = without_docs(&model[MODELLED_PROJECTION]["members"][LOCAL_MEMBER]);
    assert!(
        modelled_member.is_object(),
        "the model must declare {MODELLED_PROJECTION}${LOCAL_MEMBER}, got {modelled_member}"
    );

    for (shape_id, declared) in restated {
        let modelled = &model[shape_id];
        assert!(
            !modelled.is_null(),
            "the overlay restates {shape_id}, which the model no longer declares"
        );

        if RESTATED_OUTPUTS.contains(&shape_id.as_str()) {
            // The shapes that differ on purpose: the model's own members, restated as the
            // model declares them, plus the member AWS reports and the model does not.
            let declared_members = declared["members"]
                .as_object()
                .unwrap_or_else(|| panic!("the overlay declares {shape_id}'s members"));
            let modelled_members = modelled["members"]
                .as_object()
                .unwrap_or_else(|| panic!("the model declares {shape_id}'s members"));
            for (member, declaration) in modelled_members {
                assert_eq!(
                    without_docs(&declared_members[member]),
                    without_docs(declaration),
                    "member {member} of {shape_id} must be restated as the model declares \
                     it, got {:?}",
                    declared_members.get(member)
                );
            }
            let added: Vec<&String> = declared_members
                .keys()
                .filter(|member| !modelled_members.contains_key(*member))
                .collect();
            assert_eq!(
                added,
                vec![LOCAL_MEMBER],
                "{shape_id} may add {LOCAL_MEMBER} and nothing else, added {added:?}"
            );
            assert_eq!(
                without_docs(&declared_members[LOCAL_MEMBER]),
                modelled_member,
                "{shape_id}${LOCAL_MEMBER} must be declared as the model declares it on \
                 {MODELLED_PROJECTION}, got {:?}",
                declared_members.get(LOCAL_MEMBER)
            );
            continue;
        }

        assert_eq!(
            without_docs(declared),
            without_docs(modelled),
            "{shape_id} must be restated exactly as the model declares it"
        );
    }

    // Every shape the restated members target is itself restated: codegen reads a
    // member's target out of the one model file the declaration is generated from, so a
    // target the overlay does not carry would not resolve at all.
    for shape_id in RESTATED_OUTPUTS {
        let members = overlay[*shape_id]["members"]
            .as_object()
            .unwrap_or_else(|| panic!("the overlay declares {shape_id}'s members"))
            .clone();
        for (member, declaration) in &members {
            let target = declaration["target"]
                .as_str()
                .unwrap_or_else(|| panic!("member {member} of {shape_id} names a target"));
            assert!(
                !overlay[target].is_null(),
                "the overlay must restate {target}, the target of {shape_id}${member}"
            );
        }
    }
}
