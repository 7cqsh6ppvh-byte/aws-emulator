// SPDX-License-Identifier: CC0-1.0

//! The usage-limit member SET this service reports, and the local declaration it needs.
//!
//! Every case drives the real request path — `MultiServiceRouter::dispatch` with `POST /`,
//! `X-Amz-Target: RedshiftServerless.<Operation>` and an awsJson1_1 body — so the boundary
//! validator, the protocol codec and the handler all take part, exactly as they do for an
//! SDK client.
//!
//! RULE: every usage-limit object this service reports carries the WHOLE member set AWS
//! carries on one — the seven members the published model snapshot declares, plus
//! `featureType` (the feature the limit is taken out over) and `limitType` (the metered
//! dimension its `amount` is counted in), which AWS answers with and the snapshot does not
//! declare. The set is the same wherever a limit is reported: the create, the read, the
//! listing, the update and the delete alike.
//!
//! The rows differ along what the rule generalises over — the KIND of resource the limit is
//! taken out over (a namespace, a workgroup), the usage type, and the period — and both
//! catalogues are read out of the snapshot itself rather than written here, so a refreshed
//! model is driven as it stands. The VALUES of the two local members are pinned by
//! `tests/all/usage_limit_payload_and_name_refusals.rs`; what this suite pins is that no
//! member of the declared set goes missing and none is invented.
//!
//! The last test pins the LOCAL DECLARATION the two members need: the snapshot declares
//! neither, so the shape that carries them is generated from the overlay model
//! `smithy-model/local-additions.json` (see `smithy-model/LOCAL-ADDITIONS.md`). Everything
//! that overlay restates of the snapshot is compared against it, shape by shape, so a
//! refreshed snapshot that declares either member, adds one the overlay does not restate,
//! or changes a target, value set or constraint fails here rather than silently narrowing
//! what this service reports.

use serde_json::{json, Map, Value};

use crate::namespace_workgroup_lifecycle::{call, create_namespace, create_workgroup, emulator};

/// The published model snapshot this crate is generated from, embedded at compile time so
/// the local declaration is checked against the model rather than against a copy of it.
const SNAPSHOT: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/smithy-model/com-amazonaws-redshiftserverless-redshiftserverless.json"
));

/// The overlay model the local `UsageLimit` declaration is generated from, embedded for the
/// same reason: what it restates of the snapshot must still match it.
const OVERLAY: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/smithy-model/local-additions.json"
));

/// The shape the local declaration is of.
const USAGE_LIMIT_SHAPE: &str = "com.amazonaws.redshiftserverless#UsageLimit";

/// The shape the overlay adds for `limitType`, which the snapshot declares nowhere.
const LOCAL_SHAPE: &str = "com.amazonaws.redshiftserverless#UsageLimitLimitType";

/// The members this crate declares locally, which the snapshot does not.
const LOCAL_MEMBERS: [&str; 2] = ["featureType", "limitType"];

/// The shape whose values are the usage types a limit can be taken out over.
const USAGE_TYPE_SHAPE: &str = "com.amazonaws.redshiftserverless#UsageLimitUsageType";

/// The shape whose values are the periods a limit's amount applies to.
const PERIOD_SHAPE: &str = "com.amazonaws.redshiftserverless#UsageLimitPeriod";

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

/// The values a string-or-enum shape declares, in the order the model lists them.
///
/// A model document may spell a value set either way — a `string` shape carrying the
/// `smithy.api#enum` trait, each entry of which codegen reads the `value` of, or an `enum`
/// shape whose members carry `smithy.api#enumValue` — so both are read here and the shapes
/// compare by the set of VALUES they declare, which is what reaches the wire.
fn declared_values(shape: &Value) -> Vec<String> {
    if let Some(entries) = shape["traits"]["smithy.api#enum"].as_array() {
        return entries
            .iter()
            .filter_map(|entry| entry["value"].as_str().map(str::to_owned))
            .collect();
    }
    shape["members"]
        .as_object()
        .map(|members| {
            members
                .values()
                .filter_map(|member| {
                    member["traits"]["smithy.api#enumValue"]
                        .as_str()
                        .map(str::to_owned)
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The values `shape_id` declares in the snapshot, asserted to be a non-empty set.
fn snapshot_values(shape_id: &str) -> Vec<String> {
    let values = declared_values(&model_shapes(SNAPSHOT)[shape_id]);
    assert!(
        !values.is_empty(),
        "the snapshot must declare a value set for {shape_id}"
    );
    values
}

/// The members the snapshot declares on `UsageLimit`.
fn snapshot_members() -> Vec<String> {
    let shapes = model_shapes(SNAPSHOT);
    let members = shapes[USAGE_LIMIT_SHAPE]["members"]
        .as_object()
        .unwrap_or_else(|| panic!("the snapshot declares {USAGE_LIMIT_SHAPE} with members"))
        .keys()
        .cloned()
        .collect::<Vec<String>>();
    for local in LOCAL_MEMBERS {
        assert!(
            !members.contains(&local.to_string()),
            "the snapshot now declares {local} on {USAGE_LIMIT_SHAPE}, so the local \
             declaration should give way to the modelled member; snapshot members {members:?}"
        );
    }
    members
}

/// The whole member set a usage-limit object this service reports must carry: the
/// snapshot's, plus the two the snapshot does not declare.
fn declared_member_set() -> Vec<String> {
    let mut members = snapshot_members();
    members.extend(LOCAL_MEMBERS.iter().map(|member| (*member).to_string()));
    members.sort();
    members
}

/// Assert that `payload` is a usage-limit object carrying exactly the declared member set,
/// every member of it a filled value rather than a null.
fn assert_member_set(case: &str, site: &str, payload: &Value, expected: &[String]) {
    let object = payload
        .as_object()
        .unwrap_or_else(|| panic!("case {case:?}: {site} must report an object, got {payload}"));
    let mut reported: Vec<String> = object.keys().cloned().collect();
    reported.sort();
    assert_eq!(
        reported, expected,
        "case {case:?}: {site} must report exactly {expected:?}, got {reported:?} in {payload}"
    );
    for (member, value) in object {
        assert!(
            !value.is_null(),
            "case {case:?}: {site} must report a value for {member}, got {payload}"
        );
    }
    // `featureType` restates the feature the limit is taken out over, so it is the usage
    // type the record carries; `limitType` names that feature's metered dimension.
    assert_eq!(
        object["featureType"], object["usageType"],
        "case {case:?}: {site} must report featureType as the limited feature, got {payload}"
    );
    assert!(
        object["limitType"].as_str().is_some_and(|value| !value.is_empty()),
        "case {case:?}: {site} must name the metered dimension in limitType, got {payload}"
    );
}

#[tokio::test]
async fn every_usage_limit_this_service_reports_carries_the_whole_declared_member_set() {
    let router = emulator();
    let namespace = create_namespace(&router, "member-set-ns").await;
    let workgroup = create_workgroup(&router, "member-set-wg", "member-set-ns").await;
    let namespace_arn = namespace["namespaceArn"]
        .as_str()
        .expect("the created namespace carries an ARN")
        .to_string();
    let workgroup_arn = workgroup["workgroupArn"]
        .as_str()
        .expect("the created workgroup carries an ARN")
        .to_string();

    let expected = declared_member_set();
    // Both catalogues come from the snapshot's own shapes, so a refreshed model is driven
    // as it stands rather than over a list written out here.
    let usage_types = snapshot_values(USAGE_TYPE_SHAPE);
    let periods = snapshot_values(PERIOD_SHAPE);

    for (kind, resource_arn) in [
        ("namespace", namespace_arn.as_str()),
        ("workgroup", workgroup_arn.as_str()),
    ] {
        for usage_type in &usage_types {
            for (index, period) in periods.iter().enumerate() {
                let case = format!("{kind}/{usage_type}/{period}");
                let (status, body) = call(
                    &router,
                    "CreateUsageLimit",
                    json!({
                        "resourceArn": resource_arn,
                        "usageType": usage_type,
                        "period": period,
                        // A spread of amounts: the member set is the same whatever the cap.
                        "amount": 1 + (index as i64) * 1024,
                    }),
                )
                .await;
                assert_eq!(
                    status, 200,
                    "case {case:?}: CreateUsageLimit expected 200, got {status} with {body}"
                );
                let created = body["usageLimit"].clone();
                assert_member_set(&case, "CreateUsageLimit", &created, &expected);

                let id = created["usageLimitId"]
                    .as_str()
                    .unwrap_or_else(|| panic!("case {case:?}: a minted id, got {created}"))
                    .to_string();

                let (status, body) =
                    call(&router, "GetUsageLimit", json!({ "usageLimitId": id })).await;
                assert_eq!(
                    status, 200,
                    "case {case:?}: GetUsageLimit expected 200, got {status} with {body}"
                );
                assert_member_set(&case, "GetUsageLimit", &body["usageLimit"], &expected);

                let (status, body) = call(
                    &router,
                    "ListUsageLimits",
                    json!({ "resourceArn": resource_arn, "usageType": usage_type }),
                )
                .await;
                assert_eq!(
                    status, 200,
                    "case {case:?}: ListUsageLimits expected 200, got {status} with {body}"
                );
                let listed = body["usageLimits"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default();
                let found = listed
                    .iter()
                    .find(|limit| limit["usageLimitId"] == created["usageLimitId"])
                    .unwrap_or_else(|| {
                        panic!("case {case:?}: ListUsageLimits must report the limit: {listed:?}")
                    });
                assert_member_set(&case, "ListUsageLimits", found, &expected);

                // An update rewrites one member and keeps the rest of the record, the two
                // local members included.
                let (status, body) = call(
                    &router,
                    "UpdateUsageLimit",
                    json!({ "usageLimitId": id, "amount": 4096 }),
                )
                .await;
                assert_eq!(
                    status, 200,
                    "case {case:?}: UpdateUsageLimit expected 200, got {status} with {body}"
                );
                assert_member_set(&case, "UpdateUsageLimit", &body["usageLimit"], &expected);

                let (status, body) =
                    call(&router, "DeleteUsageLimit", json!({ "usageLimitId": id })).await;
                assert_eq!(
                    status, 200,
                    "case {case:?}: DeleteUsageLimit expected 200, got {status} with {body}"
                );
                assert_member_set(&case, "DeleteUsageLimit", &body["usageLimit"], &expected);
            }
        }
    }
}

/// `declaration` with every documentation trait dropped, recursively — and with a traits
/// object left empty by that dropped too, so a member the snapshot documents and nothing
/// else compares equal to the same member restated with no traits at all.
///
/// Documentation is prose: the overlay restates what codegen READS — targets, types, value
/// sets and constraint traits — so comparing declarations has to ignore the one trait that
/// carries no behaviour.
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

#[test]
fn the_overlay_restates_the_snapshot_exactly_but_for_the_members_it_adds() {
    // The overlay is what the local declaration is generated from, so anything it restates
    // of the snapshot — a member's target, a shape's type, an enum's values — must still BE
    // what the snapshot says, or the type on the wire would be narrower or wider than the
    // model without any other test noticing.
    let snapshot = model_shapes(SNAPSHOT);
    let overlay = model_shapes(OVERLAY);
    let restated = overlay
        .as_object()
        .expect("the overlay carries a shapes object");

    for (shape_id, declared) in restated {
        if shape_id == LOCAL_SHAPE {
            assert!(
                snapshot[shape_id].is_null(),
                "the snapshot now declares {shape_id}, so the local declaration should give \
                 way to the modelled shape"
            );
            continue;
        }
        let modelled = &snapshot[shape_id];
        assert!(
            !modelled.is_null(),
            "the overlay restates {shape_id}, which the snapshot no longer declares"
        );
        assert_eq!(
            declared["type"], modelled["type"],
            "{shape_id} must be restated with the type the snapshot gives it, got {}",
            declared["type"]
        );

        if shape_id == USAGE_LIMIT_SHAPE {
            // The one shape that differs on purpose: the snapshot's members, restated as
            // the snapshot declares them, plus the two members AWS carries and it does not.
            let declared_members = declared["members"]
                .as_object()
                .expect("the overlay declares the usage-limit members");
            let modelled_members = modelled["members"]
                .as_object()
                .expect("the snapshot declares the usage-limit members");
            for (member, modelled_member) in modelled_members {
                assert_eq!(
                    without_docs(&declared_members[member]),
                    without_docs(modelled_member),
                    "member {member} of {shape_id} must be restated as the snapshot declares \
                     it, got {:?}",
                    declared_members.get(member)
                );
            }
            let mut added: Vec<&String> = declared_members
                .keys()
                .filter(|member| !modelled_members.contains_key(*member))
                .collect();
            added.sort();
            let mut local = LOCAL_MEMBERS.to_vec();
            local.sort_unstable();
            assert_eq!(
                added.iter().map(|member| member.as_str()).collect::<Vec<_>>(),
                local,
                "{shape_id} may add {local:?} and nothing else, added {added:?}"
            );
            continue;
        }

        // A value set the overlay restates must be the snapshot's own, whichever way each
        // document spells it.
        assert_eq!(
            declared_values(declared),
            declared_values(modelled),
            "{shape_id} must be restated with the value set the snapshot declares"
        );
        assert_eq!(
            without_docs(&declared["traits"]["smithy.api#length"]),
            without_docs(&modelled["traits"]["smithy.api#length"]),
            "{shape_id} must be restated with the length the snapshot declares"
        );
        assert_eq!(
            without_docs(&declared["traits"]["smithy.api#pattern"]),
            without_docs(&modelled["traits"]["smithy.api#pattern"]),
            "{shape_id} must be restated with the pattern the snapshot declares"
        );
    }

    // The shape the local declaration is of is restated: left out of the overlay, it would
    // silently lose both members.
    assert!(
        restated.contains_key(USAGE_LIMIT_SHAPE),
        "the overlay must restate {USAGE_LIMIT_SHAPE}, the shape the local declaration is of"
    );
}
