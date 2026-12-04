// SPDX-License-Identifier: CC0-1.0

//! An aggregator GROUP's criteria, end to end through `GetInventory`: what the counts a group
//! reports are, what they are reported under, and that the criteria themselves are never a
//! reason to refuse the query.
//!
//! Every case goes through the front door a client uses — `POST /` with
//! `X-Amz-Target: AmazonSSM.GetInventory` and an `awsJson1_1` body, dispatched by the
//! multi-service router through the shared harness in `all/parameter_store.rs`. The fleet a
//! case counts over is seeded through the service's own node store
//! (`state::ComAmazonawsSsmAmazonssmState::insert_managed_node`), because a node enters it only
//! by REGISTERING and no public API of this service registers one yet — so what is registered
//! is what is counted and nothing else.
//!
//! The rule under test, asserted over TABLES whose rows differ along what the criterion's key
//! names (an attribute of the one type this store holds items of, an attribute no type
//! defines, a type nothing has collected, a name that is not a key at all), how many criteria
//! a group carries, how many groups one aggregator carries, and how many nodes the fleet
//! holds:
//!
//! **A group's filters are the CRITERIA the group counts by, not keys the query reads an
//! attribute through: "Filters define the criteria for the group. The `matchingCount` field
//! displays the number of resources that match the criteria. The `notMatchingCount` field
//! displays the number of resources that don't match the criteria" (`InventoryGroup$Filters`)
//! — so a criterion nothing satisfies is counted as the zero it matches rather than refused,
//! and the two counts are reported under the GROUP's own name.** The keys the query itself
//! reads attributes through are the ones held to the key form, which is the boundary the last
//! suite pins.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use serde_json::{json, Value};
use service_com_amazonaws_ssm_amazonssm::state::{
    ComAmazonawsSsmAmazonssmState, ManagedNodeRecord, RESOURCE_TYPE_EC2_INSTANCE,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::parameter_store::{call, error_code, router_with_engine, REGION};

/// The operation under test.
const OPERATION: &str = "GetInventory";

/// The one inventory type this service holds items of.
const TYPE: &str = "AWS:InstanceInformation";

/// The group every case counts by.
const GROUP: &str = "Counted";

/// The instant every seeded node last reported.
const LAST_PING: Duration = Duration::from_secs(1_700_000_000);

/// Node ids of the form the modelled `InstanceId` pattern admits (`i-` and 8 or 17
/// characters), one per platform the fleet spans.
const LINUX_NODE: &str = "i-0123456789abcdef0";

/// The second seeded node, on another platform.
const WINDOWS_NODE: &str = "i-0abc1234";

/// Register `count` nodes (at most two) in the harness's Region: the first on Linux, the
/// second on Windows, so a criterion over the platform matches some of the fleet and not all
/// of it.
fn seed(engine: &Arc<engine::InMemoryEngine>, count: usize) {
    let at = SystemTime::UNIX_EPOCH + LAST_PING;
    for (id, platform) in [(LINUX_NODE, "Linux"), (WINDOWS_NODE, "Windows")]
        .into_iter()
        .take(count)
    {
        let mut record = ManagedNodeRecord::registering(id, RESOURCE_TYPE_EC2_INSTANCE, at);
        record.properties.platform_type = Some(platform.to_string());
        assert!(
            engine
                .state::<ComAmazonawsSsmAmazonssmState>()
                .lock()
                .insert_managed_node(REGION, record),
            "a seeded node must carry the node id it is stored under"
        );
    }
}

/// An aggregator counting by one group whose criteria are `filters`.
fn by_group(filters: Value) -> Value {
    json!([{ "Groups": [{ "Name": GROUP, "Filters": filters }] }])
}

/// One criterion over `key`, comparing it for equality with `value`.
fn criterion(key: &str, value: &str) -> Value {
    json!({ "Key": key, "Values": [value], "Type": "Equal" })
}

/// The counts the one entity of an aggregated answer reports under `name`, as
/// `(matchingCount, notMatchingCount)` — asserting the shape they are reported in: one entity
/// belonging to no node, whose item names `type_name` as the inventory type it counted and
/// holds the two counts as the entries that member documents.
async fn group_counts(
    router: &MultiServiceRouter,
    case: &str,
    body: &Value,
    name: &str,
    type_name: &str,
) -> (String, String) {
    let (status, response) = call(router, OPERATION, body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the query to be served, got {status} with {response}"
    );
    let entities = response["Entities"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: a query carries Entities, got {response}"));
    assert_eq!(
        entities.len(),
        1,
        "case {case:?}: counts are reported as one entity, got {response}"
    );
    assert_eq!(
        entities[0]["Id"].as_str(),
        Some(""),
        "case {case:?}: a count belongs to no node, got {response}"
    );
    let item = &entities[0]["Data"][name];
    assert_eq!(
        item["TypeName"].as_str(),
        Some(type_name),
        "case {case:?}: the item names the inventory type it counted, got {response}"
    );
    let content = item["Content"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: the item carries Content, got {response}"));
    assert_eq!(
        content.len(),
        2,
        "case {case:?}: a group answers with its two counts, got {response}"
    );
    (
        content[1]["matchingCount"]
            .as_str()
            .unwrap_or_else(|| {
                panic!("case {case:?}: the second entry is the matching count, got {response}")
            })
            .to_string(),
        content[0]["notMatchingCount"]
            .as_str()
            .unwrap_or_else(|| {
                panic!("case {case:?}: the first entry is the not-matching count, got {response}")
            })
            .to_string(),
    )
}

/// THE RULE: whatever a group's criterion names, the query is served and the group reports how
/// many of the fleet satisfy the criterion beside how many do not.
#[tokio::test]
async fn a_group_counts_by_its_criteria_whatever_they_name() {
    let (router, engine) = router_with_engine();
    seed(&engine, 2);

    // (case, the criteria, the matching count, the not-matching count, the inventory type the
    // counts are reported about — the type the criteria name, when they name one this service
    // knows, and the type this query projects otherwise). The fleet holds two nodes, one of
    // them on Linux, so a criterion this store can answer matches one of them and a criterion
    // naming nothing it holds matches none.
    let rows: Vec<(&str, Value, &str, &str, &str)> = vec![
        (
            "a criterion over an attribute of the type this store holds",
            json!([criterion(&format!("{TYPE}.PlatformType"), "Linux")]),
            "1",
            "1",
            TYPE,
        ),
        (
            "a criterion no node's value satisfies",
            json!([criterion(&format!("{TYPE}.PlatformType"), "MacOS")]),
            "0",
            "2",
            TYPE,
        ),
        (
            "two criteria, which narrow together",
            json!([
                criterion(&format!("{TYPE}.PlatformType"), "Linux"),
                criterion(&format!("{TYPE}.InstanceId"), LINUX_NODE),
            ]),
            "1",
            "1",
            TYPE,
        ),
        (
            "a criterion naming a bare attribute, which is no key of any type",
            json!([criterion("PlatformType", "Linux")]),
            "0",
            "2",
            TYPE,
        ),
        (
            "a criterion naming a member of the filter itself",
            json!([criterion("TypeName", TYPE)]),
            "0",
            "2",
            TYPE,
        ),
        (
            "a criterion whose type names no inventory type",
            json!([criterion("AWS:NotAType.PlatformType", "Linux")]),
            "0",
            "2",
            TYPE,
        ),
        (
            "a criterion naming an attribute the type does not define",
            json!([criterion(&format!("{TYPE}.NotAnAttribute"), "Linux")]),
            "0",
            "2",
            TYPE,
        ),
        (
            "a criterion over a type nothing has collected",
            json!([criterion("AWS:Application.Name", "bash")]),
            "0",
            "2",
            "AWS:Application",
        ),
        (
            "a criterion asking only whether an attribute is reported",
            json!([{
                "Key": format!("{TYPE}.PlatformType"),
                "Values": ["ignored"],
                "Type": "Exists",
            }]),
            "2",
            "0",
            TYPE,
        ),
    ];

    for (case, filters, matching, not_matching, type_name) in rows {
        let body = json!({ "Aggregators": by_group(filters) });
        let counted = group_counts(&router, case, &body, GROUP, type_name).await;
        assert_eq!(
            counted,
            (matching.to_string(), not_matching.to_string()),
            "case {case:?}: expected ({matching}, {not_matching}) matching and not matching, \
             got {counted:?}"
        );
    }
}

/// THE RULE over the FLEET: the counts are computed from the nodes the Region holds, so a
/// Region holding none answers with both counts at zero rather than with a refusal or with
/// nothing.
#[tokio::test]
async fn a_group_counts_the_fleet_the_region_holds() {
    // (case, how many nodes the Region holds, the matching count, the not-matching count)
    let rows: Vec<(&str, usize, &str, &str)> = vec![
        ("a Region holding no node at all", 0, "0", "0"),
        ("a Region holding the one node that matches", 1, "1", "0"),
        ("a Region holding a node that does not match too", 2, "1", "1"),
    ];

    for (case, nodes, matching, not_matching) in rows {
        let (router, engine) = router_with_engine();
        seed(&engine, nodes);
        let body = json!({
            "Aggregators": by_group(json!([criterion(&format!("{TYPE}.PlatformType"), "Linux")])),
        });
        let counted = group_counts(&router, case, &body, GROUP, TYPE).await;
        assert_eq!(
            counted,
            (matching.to_string(), not_matching.to_string()),
            "case {case:?}: expected ({matching}, {not_matching}) matching and not matching, \
             got {counted:?}"
        );
    }
}

/// THE RULE's BOUNDARY: the keys the QUERY reads an attribute through are the ones held to the
/// key form, so the very keys a group counts by are refused when the request filters by them.
#[tokio::test]
async fn the_keys_the_query_reads_through_are_still_held_to_the_key_form() {
    let (router, engine) = router_with_engine();
    seed(&engine, 2);

    // (case, the key the request filters by, the error class it is refused with)
    let rows: Vec<(&str, String, &str)> = vec![
        (
            "a bare attribute name, which is no key",
            "PlatformType".to_string(),
            "InvalidFilter",
        ),
        (
            "a key whose type names no inventory type",
            "AWS:NotAType.PlatformType".to_string(),
            "InvalidTypeNameException",
        ),
        (
            "a key naming an attribute the type does not define",
            format!("{TYPE}.NotAnAttribute"),
            "InvalidFilter",
        ),
    ];

    for (case, key, expected) in rows {
        let body = json!({ "Filters": [criterion(&key, "Linux")] });
        let (status, response) = call(&router, OPERATION, &body).await;
        assert_eq!(
            (status, error_code(&response).as_str()),
            (400, expected),
            "case {case:?} ({key}): expected 400 {expected}, got {status} with {response}"
        );
    }
}
