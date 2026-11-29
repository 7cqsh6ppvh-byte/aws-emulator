// SPDX-License-Identifier: CC0-1.0

//! `dbParameterGroupIdentifier` as a REFERENCE to a DB parameter group, end to end over
//! the wire.
//!
//! The suite drives real `awsJson1_0` requests through the same [`MultiServiceRouter`] the
//! production router dispatches with, reusing the harness in
//! [`crate::db_instance_lifecycle`] (`router_and_engine`, `call`, `ok`) so there is one
//! wire harness for this crate.
//!
//! The rule under test: an operation whose input carries `dbParameterGroupIdentifier`
//! references the DB parameter group resource (`smithy_query(query="operation",
//! operation="CreateDbInstance,UpdateDbInstance,CreateDbCluster")` reports
//! `input_traits.references` naming `DbParameterGroupResource`), so the identifier must
//! RESOLVE to a group this account and Region has — one of the service-managed catalog's
//! entries or one this account created — before the call configures anything. An
//! identifier nothing resolves is refused with the modelled `ResourceNotFoundException`
//! (HTTP 404) and the call mutates nothing; one that resolves is attached and reported by a
//! later read.
//!
//! The assertions are a TABLE, not a replay of one recorded call: the rows span every
//! operation that takes the member and vary the identifier along what the rule generalises
//! over — the form and the length of an unresolvable identifier (including both published
//! bounds of the member's length), an identifier that is a group's NAME rather than its
//! minted id, a catalog name in the wrong case, and — for the resolving rows — a catalog
//! engine group, a per-instance-size catalog default no issue cited, and a
//! customer-created group's minted id.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_timestreaminfluxdb_amazontimestreaminfluxdb as influxdb;
use smithy_server_runtime::MultiServiceRouter;

use crate::db_instance_lifecycle::{call, ok, router_and_engine};

/// The whole fixed text this service answers a DB parameter group lookup miss with. It
/// interpolates nothing: the identifier the request asked for is reported in the
/// `resourceId` member the model marks required on `ResourceNotFoundException`.
const NOT_FOUND_MESSAGE: &str = "The parameter group with id does not exist";

/// The `resourceType` a parameter-group refusal carries.
const RESOURCE_TYPE: &str = "DB_PARAMETER_GROUP";

/// A router whose account holds the AWS Marketplace subscription a read-replicas cluster
/// is gated behind, so a `CreateDbCluster` row here is refused (or served) for the reason
/// the row is about and not for a missing subscription. A buyer subscribes in AWS
/// Marketplace, out of band of every operation here, so the grant goes through the store
/// seam.
fn subscribed_router() -> MultiServiceRouter {
    let (router, engine): (MultiServiceRouter, Arc<engine::InMemoryEngine>) = router_and_engine();
    influxdb::state::subscribe_account_to_marketplace_offering(
        &*engine,
        influxdb::state::READ_REPLICAS_OFFERING,
    )
    .expect("the shared engine holds this service's store");
    router
}

/// Every operation whose input carries `dbParameterGroupIdentifier` and references the DB
/// parameter group resource. `UpdateDbCluster` models the member too but is not
/// implemented yet (it answers 501), so it has no row here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Site {
    /// `CreateDbInstance` — attaches the group to a brand-new DB instance.
    CreateInstance,
    /// `UpdateDbInstance` — attaches the group to a live DB instance.
    UpdateInstance,
    /// `CreateDbCluster` — attaches the group to a brand-new DB cluster.
    CreateCluster,
}

impl Site {
    /// Every site the rule holds over.
    const ALL: &'static [Site] = &[
        Site::CreateInstance,
        Site::UpdateInstance,
        Site::CreateCluster,
    ];

    /// The operation this site calls.
    fn operation(self) -> &'static str {
        match self {
            Site::CreateInstance => "CreateDbInstance",
            Site::UpdateInstance => "UpdateDbInstance",
            Site::CreateCluster => "CreateDbCluster",
        }
    }
}

/// The minimum a `CreateDbInstance` request must carry, per the model's `@required`
/// members (`name`, `password`, `dbInstanceType`, `vpcSubnetIds`, `vpcSecurityGroupIds`,
/// `allocatedStorage`).
fn instance_create(name: &str) -> Value {
    json!({
        "name": name,
        "password": "supersecret1",
        "dbInstanceType": "db.influx.medium",
        "allocatedStorage": 20,
        "vpcSubnetIds": ["subnet-aaa", "subnet-bbb"],
        "vpcSecurityGroupIds": ["sg-aaa"],
    })
}

/// The minimum a `CreateDbCluster` request must carry: the model's `@required` members
/// (`name`, `vpcSubnetIds`, `vpcSecurityGroupIds`) plus the `dbInstanceType` its nodes
/// run.
fn cluster_create(name: &str) -> Value {
    json!({
        "name": name,
        "dbInstanceType": "db.influx.medium",
        "vpcSubnetIds": ["subnet-aaa", "subnet-bbb"],
        "vpcSecurityGroupIds": ["sg-aaa"],
    })
}

/// The request that attaches `identifier` at `site`: a create of the resource called
/// `name`, or a partial update of the live instance `target`.
fn attach_request(site: Site, name: &str, target: &str, identifier: &str) -> Value {
    let mut body = match site {
        Site::CreateInstance => instance_create(name),
        Site::CreateCluster => cluster_create(name),
        Site::UpdateInstance => json!({ "identifier": target }),
    };
    body["dbParameterGroupIdentifier"] = json!(identifier);
    body
}

/// The `id` in a response body.
fn id_of(case: &str, body: &Value) -> String {
    body["id"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a string `id`, got {body}"))
        .to_string()
}

/// The `name` values a list answer reports.
fn listed_names(case: &str, body: &Value) -> Vec<String> {
    body["items"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: expected an `items` list, got {body}"))
        .iter()
        .map(|item| item["name"].as_str().unwrap_or_default().to_string())
        .collect()
}

/// Create one DB instance and hand back its service-generated id.
async fn live_instance(router: &MultiServiceRouter, case: &str, name: &str) -> String {
    let created = ok(case, call(router, "CreateDbInstance", instance_create(name)).await);
    id_of(case, &created)
}

/// Create one customer DB parameter group and hand back its minted id.
async fn customer_group(router: &MultiServiceRouter, case: &str, name: &str) -> String {
    let created = ok(
        case,
        call(router, "CreateDbParameterGroup", json!({ "name": name })).await,
    );
    id_of(case, &created)
}

/// The identifiers of every DB parameter group this account and Region reports, read back
/// through `ListDbParameterGroups` — so a row that calls an identifier "resolvable" is
/// grounded in what the service itself lists rather than in a hand-written name.
async fn listed_group_ids(router: &MultiServiceRouter, case: &str) -> Vec<String> {
    let listed = ok(case, call(router, "ListDbParameterGroups", json!({})).await);
    listed["items"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: expected an `items` list, got {listed}"))
        .iter()
        .map(|item| item["id"].as_str().unwrap_or_default().to_string())
        .collect()
}

/// Assert `answer` is this service's parameter-group lookup miss, naming `identifier`.
fn assert_not_found(case: &str, identifier: &str, answer: &(u16, Value)) {
    let (status, body) = answer;
    assert_eq!(
        *status, 404,
        "case {case:?}: expected HTTP 404, got {status} with {body}"
    );
    assert!(
        body["__type"]
            .as_str()
            .unwrap_or_default()
            .ends_with("ResourceNotFoundException"),
        "case {case:?}: expected a ResourceNotFoundException, got {body}"
    );
    assert_eq!(
        body["message"].as_str(),
        Some(NOT_FOUND_MESSAGE),
        "case {case:?}: expected the message {NOT_FOUND_MESSAGE:?}, got {:?}",
        body["message"]
    );
    assert_eq!(
        body["resourceId"].as_str(),
        Some(identifier),
        "case {case:?}: the refusal must name the identifier asked for, got {body}"
    );
    assert_eq!(
        body["resourceType"].as_str(),
        Some(RESOURCE_TYPE),
        "case {case:?}: unexpected resourceType in {body}"
    );
}

#[tokio::test]
async fn an_identifier_no_group_resolves_is_refused_and_configures_nothing() {
    let router = subscribed_router();

    // A customer-created group, so one row can ask with a group's NAME where the member
    // takes its minted id.
    let named_group = "Refgroupbyname";
    let named_group_id = customer_group(&router, "setup: a customer group", named_group).await;

    // `DbParameterGroupIdentifier` is length 3..64, pattern `^[a-zA-Z0-9]+$`
    // (`smithy_query(query="operation", operation="CreateDbInstance")`): every row below
    // satisfies the member's own constraints and still resolves to no group.
    let rows: Vec<(String, String)> = vec![
        ("an id nothing minted".to_string(), "abc123def4".to_string()),
        (
            "an id at the modelled minimum length 3".to_string(),
            "zzz".to_string(),
        ),
        (
            "an id at the modelled maximum length 64".to_string(),
            "f".repeat(64),
        ),
        (
            // A catalog entry's id is its name, matched exactly.
            "a service-managed catalog name in the wrong case".to_string(),
            "influxdbv3core".to_string(),
        ),
        (
            "a customer group's name instead of its minted id".to_string(),
            named_group.to_string(),
        ),
    ];

    for site in Site::ALL {
        for (index, (row, identifier)) in rows.iter().enumerate() {
            let case = format!("{} with {row}", site.operation());
            // A name of its own per row, so a row's refusal is visible as that name being
            // absent from the listings afterwards.
            let name = format!("refmiss-{}-{index}", site.operation().to_lowercase());

            // An update needs a live instance to aim at: the refusal must be about the
            // group, not about the target. The record is read BEFORE the refused call so
            // the comparison afterwards covers every member, the status included.
            let target = match site {
                Site::UpdateInstance => live_instance(&router, &case, &name).await,
                _ => String::new(),
            };
            let before = match site {
                Site::UpdateInstance => Some(ok(
                    &case,
                    call(&router, "GetDbInstance", json!({ "identifier": &target })).await,
                )),
                _ => None,
            };

            let answer = call(
                &router,
                site.operation(),
                attach_request(*site, &name, &target, identifier),
            )
            .await;
            assert_not_found(&case, identifier, &answer);

            match site {
                Site::CreateInstance => {
                    let listed =
                        ok(&case, call(&router, "ListDbInstances", json!({})).await);
                    assert!(
                        !listed_names(&case, &listed).contains(&name),
                        "case {case:?}: the refused create must persist no instance, \
                         got {listed}"
                    );
                }
                Site::CreateCluster => {
                    let clusters = ok(&case, call(&router, "ListDbClusters", json!({})).await);
                    assert!(
                        !listed_names(&case, &clusters).contains(&name),
                        "case {case:?}: the refused create must persist no cluster, \
                         got {clusters}"
                    );
                    // A cluster's nodes are DB instances named after it, so a refused
                    // create must leave none of those either.
                    let instances =
                        ok(&case, call(&router, "ListDbInstances", json!({})).await);
                    let nodes: Vec<String> = listed_names(&case, &instances)
                        .into_iter()
                        .filter(|listed| listed.starts_with(&name))
                        .collect();
                    assert!(
                        nodes.is_empty(),
                        "case {case:?}: the refused create must persist no node, \
                         got {nodes:?}"
                    );
                }
                Site::UpdateInstance => {
                    let after = ok(
                        &case,
                        call(&router, "GetDbInstance", json!({ "identifier": &target })).await,
                    );
                    assert_eq!(
                        Some(&after),
                        before.as_ref(),
                        "case {case:?}: the refused update must leave the record as it \
                         was, got {after}"
                    );
                }
            }
        }
    }

    // The group the rows named by its name is still the only customer group there is, and
    // it reads back by its minted id: nothing above created a group to make an identifier
    // resolve.
    let fetched = ok(
        "the named group is untouched",
        call(
            &router,
            "GetDbParameterGroup",
            json!({ "identifier": &named_group_id }),
        )
        .await,
    );
    assert_eq!(
        fetched["name"].as_str(),
        Some(named_group),
        "case \"the named group is untouched\": expected the stored group, got {fetched}"
    );
}

#[tokio::test]
async fn an_identifier_a_group_resolves_is_attached_and_read_back() {
    let router = subscribed_router();
    let customer_group_id = customer_group(&router, "setup: a customer group", "Refgroup").await;

    // The resolvable identifiers: two of the service-managed catalog's engine groups, one
    // of its per-instance-size defaults (the largest size the modelled `DbInstanceType`
    // enum declares, which the issue did not cite), and a group this account created.
    let rows: Vec<(String, String)> = vec![
        (
            "a catalog engine group".to_string(),
            "InfluxDBV3Core".to_string(),
        ),
        (
            "a catalog engine group with a node count".to_string(),
            "InfluxDBV3Enterprise1Node".to_string(),
        ),
        (
            "a catalog per-instance-size default".to_string(),
            "InfluxDBV3Core24xlargeDefault".to_string(),
        ),
        (
            "a customer-created group's minted id".to_string(),
            customer_group_id.clone(),
        ),
    ];

    // Every row names a group the service itself reports, so "resolvable" is grounded in
    // the listing rather than in these literals.
    let listed = listed_group_ids(&router, "the groups this account has").await;
    for (row, identifier) in &rows {
        assert!(
            listed.contains(identifier),
            "case {row:?}: ListDbParameterGroups must report {identifier:?}, got {listed:?}"
        );
    }

    for site in Site::ALL {
        for (index, (row, identifier)) in rows.iter().enumerate() {
            let case = format!("{} with {row}", site.operation());
            let name = format!("refhit-{}-{index}", site.operation().to_lowercase());

            let target = match site {
                Site::UpdateInstance => live_instance(&router, &case, &name).await,
                _ => String::new(),
            };
            let answer = ok(
                &case,
                call(
                    &router,
                    site.operation(),
                    attach_request(*site, &name, &target, identifier),
                )
                .await,
            );

            // The read-back: whichever resource the call configured reports the group it
            // attached.
            let fetched = match site {
                Site::CreateCluster => {
                    let cluster_id = answer["dbClusterId"].as_str().unwrap_or_else(|| {
                        panic!("case {case:?}: expected a dbClusterId, got {answer}")
                    });
                    ok(
                        &case,
                        call(&router, "GetDbCluster", json!({ "dbClusterId": cluster_id })).await,
                    )
                }
                _ => {
                    let instance_id = id_of(&case, &answer);
                    ok(
                        &case,
                        call(
                            &router,
                            "GetDbInstance",
                            json!({ "identifier": &instance_id }),
                        )
                        .await,
                    )
                }
            };
            assert_eq!(
                fetched["dbParameterGroupIdentifier"].as_str(),
                Some(identifier.as_str()),
                "case {case:?}: expected the attached group {identifier:?}, got {fetched}"
            );
            if *site != Site::CreateCluster {
                assert_eq!(
                    answer["dbParameterGroupIdentifier"].as_str(),
                    Some(identifier.as_str()),
                    "case {case:?}: the answer must report the attached group \
                     {identifier:?}, got {answer}"
                );
            }
        }
    }
}
