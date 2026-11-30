// SPDX-License-Identifier: CC0-1.0

//! The instance-type contract of `CreateElasticsearchDomain`, driven as real
//! restJson1 requests through the router.
//!
//! The rule under test: the instance-type enum this surface's cluster members
//! target declares the service's whole published hardware catalog, so every type
//! the service offers is accepted and persisted and only a string outside the
//! catalog is refused.
//!
//! A domain is one resource published through two API versions, and each version
//! spells the same hardware with its own engine suffix, so the catalog is
//! checked against the one the 2021-01-01 surface of this same service publishes
//! in this repo rather than written out by hand:
//!
//! ```text
//! smithy_query(query="shape",shape="ESPartitionInstanceType",model_path="services/service-com-amazonaws-elasticsearchservice-amazonelasticsearchservice2015/smithy-model/com-amazonaws-elasticsearchservice-amazonelasticsearchservice2015.json")
//! smithy_query(query="shape",shape="OpenSearchPartitionInstanceType",model_path="services/service-com-amazonaws-opensearch-amazonopensearchservice/smithy-model/com-amazonaws-opensearch-amazonopensearchservice.json")
//! ```
//!
//! The published snapshot declares a narrower catalog than the service offers, so
//! the shapes that carry an instance type are declared from this crate's own
//! overlay model (`smithy-model/LOCAL-ADDITIONS.md`); the last suite below pins
//! that overlay against the snapshot, shape for shape.
//!
//! The accepted rows below are one per hardware family the catalog carries plus
//! every size of the burstable family, the warm rows cover the member whose
//! target is the warm catalog, and the rejected rows are the ways a string can
//! fall outside a catalog: a missing suffix, the other surface's suffix, a
//! family no member names, a size the family has no member for, and a
//! case-shifted member.

use serde_json::{json, Value};
use service_com_amazonaws_elasticsearchservice_amazonelasticsearchservice2015::ops::types::{
    E_S_PARTITION_INSTANCE_TYPE_VALUES, E_S_WARM_PARTITION_INSTANCE_TYPE_VALUES,
};
use service_com_amazonaws_opensearch_amazonopensearchservice::ops::types::{
    OPEN_SEARCH_PARTITION_INSTANCE_TYPE_VALUES, OPEN_SEARCH_WARM_PARTITION_INSTANCE_TYPE_VALUES,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{call_in, router, Answer};

/// The region the test signs for.
const REGION: &str = "us-west-2";

/// The suffix this surface's catalog spells a hardware name with.
const THIS_SUFFIX: &str = ".elasticsearch";

/// The suffix the 2021-01-01 surface's catalog spells the same hardware with.
const OTHER_SUFFIX: &str = ".search";

/// Hardware families published on the 2021-01-01 surface only, so this surface's
/// catalog carries no member for them. When that surface gains a family this one
/// does not publish, the catalog test below fails: add the family here, beside
/// the note in `smithy-model/LOCAL-ADDITIONS.md` saying why this surface has no
/// member for it — never to make the comparison pass.
const OTHER_SURFACE_ONLY_FAMILIES: [&str; 1] = ["or1"];

/// This crate's overlay model, which the two catalogs and the shapes carrying
/// them are declared from.
const OVERLAY: &str = include_str!("../../smithy-model/local-additions.json");

/// The published snapshot the overlay is restated against.
const SNAPSHOT: &str = include_str!(
    "../../smithy-model/com-amazonaws-elasticsearchservice-amazonelasticsearchservice2015.json"
);

/// The documentation trait, the one trait the overlay leaves out of a shape it
/// restates: it is prose, and codegen reads none of it.
const DOCUMENTATION: &str = "smithy.api#documentation";

/// The one key of an operation the overlay leaves out: an operation is restated
/// only so the input it names carries its method and URI, and the generated
/// service definition keeps reading an operation's errors from the snapshot.
const OMITTED_OPERATION_KEY: &str = "errors";

async fn create(router: &MultiServiceRouter, body: &Value) -> Answer {
    call_in(router, REGION, "POST", "/2015-01-01/es/domain", Some(body)).await
}

async fn describe(router: &MultiServiceRouter, name: &str) -> Answer {
    call_in(
        router,
        REGION,
        "GET",
        &format!("/2015-01-01/es/domain/{name}"),
        None,
    )
    .await
}

/// This surface's spelling of a hardware name the other surface publishes, or
/// `None` for a family only that surface carries.
fn this_surfaces_spelling(published: &str) -> Option<String> {
    let hardware = published.strip_suffix(OTHER_SUFFIX)?;
    let family = hardware.split('.').next()?;
    if OTHER_SURFACE_ONLY_FAMILIES.contains(&family) {
        return None;
    }
    Some(format!("{hardware}{THIS_SUFFIX}"))
}

/// The family a catalog member names its hardware generation with.
fn family(instance_type: &str) -> &str {
    instance_type.split('.').next().unwrap_or(instance_type)
}

/// One member of every family the cluster catalog declares — read off the
/// catalog itself, so a family added to it is covered here without this suite
/// being touched. The warm families are left to the warm member below, since the
/// cluster member's own doc says UltraWarm types are not data instance types.
fn one_per_data_family() -> Vec<&'static str> {
    let mut rows: Vec<&'static str> = Vec::new();
    for &value in E_S_PARTITION_INSTANCE_TYPE_VALUES {
        if E_S_WARM_PARTITION_INSTANCE_TYPE_VALUES.contains(&value) {
            continue;
        }
        if !rows.iter().any(|row| family(row) == family(value)) {
            rows.push(value);
        }
    }
    rows
}

/// Every member of one family the catalog declares, in the order it lists them.
fn whole_family(wanted: &str) -> Vec<&'static str> {
    E_S_PARTITION_INSTANCE_TYPE_VALUES
        .iter()
        .copied()
        .filter(|value| family(value) == wanted)
        .collect()
}

/// Create a domain on `instance_type` and read it back: the type asked for is
/// what the create reports and what a later read reports.
async fn accepted_and_persisted(case: &str, name: &str, body: Value, pointer: &str, expected: &str) {
    let router = router();
    let created = create(&router, &body).await;
    assert_eq!(
        created.status, 200,
        "case {case:?}: create must answer 200, got {} {}",
        created.status, created.body
    );
    assert_eq!(
        created.at(case, pointer),
        &json!(expected),
        "case {case:?}: the created domain must report {expected:?}, got {:?}",
        created.body.pointer(pointer)
    );

    let read = describe(&router, name).await;
    assert_eq!(
        read.at(case, pointer),
        &json!(expected),
        "case {case:?}: a later describe must report the stored {expected:?}, got {:?}",
        read.body.pointer(pointer)
    );
}

/// RULE: the catalog this surface declares is the service's published hardware
/// in this surface's spelling — the same hardware the 2021-01-01 surface of this
/// service publishes, family for family and size for size.
#[test]
fn the_catalog_is_the_published_hardware_in_this_surfaces_spelling() {
    for (case, published, declared) in [
        (
            "the cluster catalog",
            OPEN_SEARCH_PARTITION_INSTANCE_TYPE_VALUES,
            E_S_PARTITION_INSTANCE_TYPE_VALUES,
        ),
        (
            "the warm catalog",
            OPEN_SEARCH_WARM_PARTITION_INSTANCE_TYPE_VALUES,
            E_S_WARM_PARTITION_INSTANCE_TYPE_VALUES,
        ),
    ] {
        let mut expected: Vec<String> =
            published.iter().filter_map(|v| this_surfaces_spelling(v)).collect();
        expected.sort_unstable();
        let mut actual: Vec<String> = declared.iter().map(|v| (*v).to_string()).collect();
        actual.sort_unstable();
        assert_eq!(
            actual, expected,
            "case {case:?}: expected the published hardware in this surface's spelling, got \
             {actual:?}"
        );
    }
}

/// RULE: every family the catalog declares is accepted, and the created domain
/// reports the type it was asked for.
#[tokio::test]
async fn every_declared_family_is_accepted_and_persisted() {
    for (index, instance_type) in one_per_data_family().into_iter().enumerate() {
        let name = format!("instance-type-{index}");
        accepted_and_persisted(
            instance_type,
            &name,
            json!({
                "DomainName": name,
                "ElasticsearchVersion": "7.10",
                "ElasticsearchClusterConfig": {"InstanceType": instance_type, "InstanceCount": 1},
                "EBSOptions": {"EBSEnabled": true, "VolumeType": "gp2", "VolumeSize": 10}
            }),
            "/DomainStatus/ElasticsearchClusterConfig/InstanceType",
            instance_type,
        )
        .await;
    }
}

/// RULE: the rule holds size by size as well as family by family — the burstable
/// family, the cheapest class and the one a cost-capped harness asks for, is
/// accepted at every size the catalog declares.
#[tokio::test]
async fn the_burstable_family_is_accepted_at_every_declared_size() {
    let sizes = whole_family("t3");
    assert!(
        sizes.len() > 1,
        "the burstable family must declare more than one size, got {sizes:?}"
    );
    for (index, instance_type) in sizes.into_iter().enumerate() {
        let name = format!("burstable-{index}");
        accepted_and_persisted(
            instance_type,
            &name,
            json!({
                "DomainName": name,
                "ElasticsearchVersion": "7.10",
                "ElasticsearchClusterConfig": {"InstanceType": instance_type, "InstanceCount": 1},
                "EBSOptions": {"EBSEnabled": true, "VolumeType": "gp2", "VolumeSize": 10}
            }),
            "/DomainStatus/ElasticsearchClusterConfig/InstanceType",
            instance_type,
        )
        .await;
    }
}

/// The same catalog is the target of `DedicatedMasterType`, so the rule holds
/// there too: a member of it is accepted and persisted.
#[tokio::test]
async fn the_dedicated_master_type_takes_the_same_instance_types() {
    for (index, instance_type) in [
        "m3.medium.elasticsearch",
        "c5.large.elasticsearch",
        "r6g.large.elasticsearch",
    ]
    .into_iter()
    .enumerate()
    {
        let name = format!("master-type-{index}");
        accepted_and_persisted(
            instance_type,
            &name,
            json!({
                "DomainName": name,
                "ElasticsearchVersion": "7.10",
                "ElasticsearchClusterConfig": {
                    "InstanceType": "t3.medium.elasticsearch",
                    "InstanceCount": 2,
                    "DedicatedMasterEnabled": true,
                    "DedicatedMasterType": instance_type,
                    "DedicatedMasterCount": 3
                }
            }),
            "/DomainStatus/ElasticsearchClusterConfig/DedicatedMasterType",
            instance_type,
        )
        .await;
    }
}

/// `WarmType` targets the warm catalog, so the rule holds over that catalog's
/// whole member set.
#[tokio::test]
async fn the_warm_type_takes_every_declared_warm_instance_type() {
    for (index, warm_type) in E_S_WARM_PARTITION_INSTANCE_TYPE_VALUES.iter().enumerate() {
        let name = format!("warm-type-{index}");
        accepted_and_persisted(
            warm_type,
            &name,
            json!({
                "DomainName": name,
                "ElasticsearchVersion": "7.10",
                "ElasticsearchClusterConfig": {
                    "InstanceType": "r6g.large.elasticsearch",
                    "InstanceCount": 2,
                    "WarmEnabled": true,
                    "WarmType": warm_type,
                    "WarmCount": 2
                }
            }),
            "/DomainStatus/ElasticsearchClusterConfig/WarmType",
            warm_type,
        )
        .await;
    }
}

/// A string the catalog does not declare is refused with HTTP 400
/// `ValidationException`, and no domain is created for it.
#[tokio::test]
async fn an_instance_type_outside_the_catalog_is_refused_and_stores_nothing() {
    for (case, instance_type) in [
        ("no engine suffix", "t3.small"),
        ("the other surface's suffix", "t3.small.search"),
        (
            "a family no member names",
            "m7g.large.elasticsearch",
        ),
        ("a case-shifted member", "T3.small.elasticsearch"),
        (
            "a size the burstable family has no member for",
            "t3.4xlarge.elasticsearch",
        ),
        (
            "a size the previous burstable family has no member for",
            "t2.24xlarge.elasticsearch",
        ),
    ] {
        assert!(
            !E_S_PARTITION_INSTANCE_TYPE_VALUES.contains(&instance_type),
            "case {case:?}: {instance_type:?} must be outside the catalog"
        );
        let router = router();
        let name = "rejected-domain";
        let created = create(
            &router,
            &json!({
                "DomainName": name,
                "ElasticsearchVersion": "7.10",
                "ElasticsearchClusterConfig": {"InstanceType": instance_type, "InstanceCount": 1}
            }),
        )
        .await;
        assert_eq!(
            created.status, 400,
            "case {case:?} ({instance_type:?}): must be refused with 400, got {} {}",
            created.status, created.body
        );
        assert!(
            created.error_type.contains("ValidationException"),
            "case {case:?} ({instance_type:?}): the error must be ValidationException, got {:?} / {}",
            created.error_type,
            created.body
        );

        let read = describe(&router, name).await;
        assert_eq!(
            read.status, 404,
            "case {case:?} ({instance_type:?}): a refused create must store no domain, got {} {}",
            read.status, read.body
        );
    }
}

/// RULE: the catalog belongs to the TYPE, not to one operation — the limits read
/// names an instance type on its own path, so a member of the catalog is carried
/// past the boundary there too (to a handler this emulator has not written yet,
/// which is why the assertion is "not refused for the type") and a string outside
/// it is refused with the clause stated at that member.
#[tokio::test]
async fn the_limits_read_takes_the_same_catalog_on_its_path() {
    let router = router();

    for instance_type in ["t3.small.elasticsearch", "r6gd.16xlarge.elasticsearch"] {
        let answer = call_in(
            &router,
            REGION,
            "GET",
            &format!("/2015-01-01/es/instanceTypeLimits/7.10/{instance_type}"),
            None,
        )
        .await;
        assert_ne!(
            answer.status, 400,
            "case {instance_type:?}: a declared instance type must not be refused, got {} {}",
            answer.status, answer.body
        );
        assert!(
            !answer.body.to_string().contains("enum value set"),
            "case {instance_type:?}: a declared instance type states no value set, got {}",
            answer.body
        );
    }

    for instance_type in ["t3.4xlarge.elasticsearch", "m7g.large.elasticsearch"] {
        let answer = call_in(
            &router,
            REGION,
            "GET",
            &format!("/2015-01-01/es/instanceTypeLimits/7.10/{instance_type}"),
            None,
        )
        .await;
        assert_eq!(
            answer.status, 400,
            "case {instance_type:?}: a type outside the catalog must be refused with 400, got {} {}",
            answer.status, answer.body
        );
        let message = answer.text(instance_type, "/message");
        assert!(
            message.contains("at 'instanceType'") && message.contains("enum value set"),
            "case {instance_type:?}: the clause must be stated at the path member, got {message:?}"
        );
    }
}

/// Every trait a shape carries except its prose documentation, which the overlay
/// leaves out because codegen reads none of it.
fn traits_without_documentation(shape: &Value) -> serde_json::Map<String, Value> {
    shape
        .get("traits")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter(|(name, _)| name != DOCUMENTATION)
        .collect()
}

/// The values an enumerated shape declares, in declaration order.
fn declared_values(shape: &Value) -> Vec<String> {
    shape
        .get("members")
        .and_then(Value::as_object)
        .map(|members| {
            members
                .values()
                .filter_map(|member| {
                    member
                        .pointer("/traits/smithy.api#enumValue")
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                })
                .collect()
        })
        .unwrap_or_default()
}

/// RULE: the checked-in value mirrors the crate reads at runtime carry exactly the
/// catalogs the overlay declares — so the set a caller is told about and the set
/// validation admits cannot drift apart, not even into two sets of equal size.
#[test]
fn the_value_mirrors_carry_the_overlays_catalogs() {
    let overlay: Value = serde_json::from_str(OVERLAY).expect("the overlay model parses");
    for (case, shape_id, mirror) in [
        (
            "the cluster catalog",
            "com.amazonaws.elasticsearchservice#ESPartitionInstanceType",
            E_S_PARTITION_INSTANCE_TYPE_VALUES,
        ),
        (
            "the warm catalog",
            "com.amazonaws.elasticsearchservice#ESWarmPartitionInstanceType",
            E_S_WARM_PARTITION_INSTANCE_TYPE_VALUES,
        ),
    ] {
        let mut declared = declared_values(&overlay["shapes"][shape_id]);
        declared.sort_unstable();
        let mut mirrored: Vec<String> = mirror.iter().map(|value| (*value).to_string()).collect();
        mirrored.sort_unstable();
        assert_eq!(
            mirrored, declared,
            "case {case:?}: the mirror must carry the declared catalog, got {mirrored:?}"
        );
    }
}

/// RULE: the overlay restates the snapshot and differs from it ONLY in the two
/// catalogs — every other shape it carries keeps the snapshot's type, traits,
/// members, targets and bindings, so a request is read exactly as the published
/// model binds it.
#[test]
fn the_overlay_restates_the_snapshot_but_for_the_wider_catalogs() {
    let overlay: Value = serde_json::from_str(OVERLAY).expect("the overlay model parses");
    let snapshot: Value = serde_json::from_str(SNAPSHOT).expect("the snapshot model parses");
    let published = snapshot["shapes"]
        .as_object()
        .expect("the snapshot declares shapes");
    let restated_shapes = overlay["shapes"]
        .as_object()
        .expect("the overlay declares shapes");
    assert!(
        !restated_shapes.is_empty(),
        "the overlay must restate at least one shape"
    );

    for (id, restated) in restated_shapes {
        let case = id.as_str();
        let published = published
            .get(id)
            .unwrap_or_else(|| panic!("case {case:?}: the snapshot must declare this shape too"));
        assert_eq!(
            restated.get("type"),
            published.get("type"),
            "case {case:?}: the restated shape must keep the published type, got {:?}",
            restated.get("type")
        );
        assert_eq!(
            traits_without_documentation(restated),
            traits_without_documentation(published),
            "case {case:?}: the restated shape must keep the published traits"
        );
        for part in ["input", "output"] {
            if restated.get(part).is_some() {
                assert_eq!(
                    restated.get(part),
                    published.get(part),
                    "case {case:?}: the restated operation must keep the published {part}"
                );
            }
        }
        if restated.get("type") == Some(&json!("operation")) {
            // Every key the published operation carries is restated, except the
            // one named above — so a key codegen starts reading off the
            // operation an input is baked from cannot go missing unnoticed.
            let published_keys: Vec<&String> = published
                .as_object()
                .expect("the published operation is an object")
                .keys()
                .filter(|key| key.as_str() != OMITTED_OPERATION_KEY)
                .collect();
            let restated_keys: Vec<&String> = restated
                .as_object()
                .expect("the restated operation is an object")
                .keys()
                .collect();
            assert_eq!(
                restated_keys, published_keys,
                "case {case:?}: the restated operation must carry every published key but \
                 {OMITTED_OPERATION_KEY:?}, got {restated_keys:?}"
            );
        }

        let Some(restated_members) = restated.get("members").and_then(Value::as_object) else {
            // A shape the overlay carries for its TYPE alone: its members are
            // read from the snapshot through their own declaration.
            continue;
        };
        if restated.get("type") == Some(&json!("enum")) {
            let declared = declared_values(restated);
            for value in declared_values(published) {
                assert!(
                    declared.contains(&value),
                    "case {case:?}: the restated catalog must carry every published value, \
                     {value:?} is missing from {declared:?}"
                );
            }
            continue;
        }
        let published_members = published
            .get("members")
            .and_then(Value::as_object)
            .unwrap_or_else(|| panic!("case {case:?}: the published shape must declare members"));
        assert_eq!(
            restated_members.keys().collect::<Vec<_>>(),
            published_members.keys().collect::<Vec<_>>(),
            "case {case:?}: the restated shape must declare the published members"
        );
        for (member, restated_member) in restated_members {
            let published_member = &published_members[member];
            assert_eq!(
                restated_member.get("target"),
                published_member.get("target"),
                "case {case:?}: member {member:?} must keep the published target, got {:?}",
                restated_member.get("target")
            );
            assert_eq!(
                traits_without_documentation(restated_member),
                traits_without_documentation(published_member),
                "case {case:?}: member {member:?} must keep the published traits"
            );
        }
    }
}
