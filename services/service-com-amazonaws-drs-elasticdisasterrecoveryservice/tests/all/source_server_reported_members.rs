// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for the members a reported `SourceServer` carries.
//!
//! The rule under test: every member of the modelled `SourceServer` structure that
//! the store holds for a server is reported from that stored value, and a member the
//! store holds nothing for is left out of the answer rather than guessed — whichever
//! read reaches the server (a whole-store describe, a filtered describe, or one page
//! of a paginated walk), and reading never changes what the next caller sees.
//!
//! `multiAzEnabledType` is one such member, so it is a row here beside the members
//! that were already reported (`tags`, `sourceProperties`, `stagingArea`); its value
//! catalog is the one the model generated
//! (`ops::types::MULTI_AZ_ENABLED_TYPE_VALUES`, rendered from
//! `SourceServer$multiAzEnabledType`), so no row names a value by hand.
//!
//! Source servers are registered by the replication agent, which this slice does not
//! model, so the store is seeded through the crate's public state module — the same
//! store `DescribeSourceServers` reads.

use serde_json::{json, Value};
use service_com_amazonaws_drs_elasticdisasterrecoveryservice::ops::types::{
    IdentificationHints, NetworkInterface, MULTI_AZ_ENABLED_TYPE_VALUES,
};
use service_com_amazonaws_drs_elasticdisasterrecoveryservice::state::{self, SourceServerRecord};
use smithy_server_runtime::MultiServiceRouter;

use crate::replication_configuration_template_lifecycle::{
    call, drs_with_engine, initialize, items, Answer, REGION,
};

/// One seeded source server: what the store holds for it.
#[derive(Debug, Clone)]
struct Seed {
    case: &'static str,
    /// The `multiAzEnabledType` the store holds, or `None` for a server with no
    /// Multi-AZ setting at all.
    multi_az: Option<&'static str>,
    staging_account: Option<&'static str>,
    tags: &'static [(&'static str, &'static str)],
    instance_id: Option<&'static str>,
    mac_address: Option<&'static str>,
}

/// The rows: the modelled Multi-AZ values (every entry of the generated catalog),
/// each beside a different combination of the other stored members, plus the rows
/// that hold no Multi-AZ setting — the boundary of "absent is reported as absent".
fn seeds() -> Vec<Seed> {
    let mut rows = vec![Seed {
        case: "nothing but an id",
        multi_az: None,
        staging_account: None,
        tags: &[],
        instance_id: None,
        mac_address: None,
    }];

    for value in MULTI_AZ_ENABLED_TYPE_VALUES {
        rows.push(Seed {
            case: "multi-az only",
            multi_az: Some(value),
            staging_account: None,
            tags: &[],
            instance_id: None,
            mac_address: None,
        });
        rows.push(Seed {
            case: "multi-az beside every other stored member",
            multi_az: Some(value),
            staging_account: Some("111111111111"),
            tags: &[("env", "test"), ("tier", "db")],
            instance_id: Some("i-0123456789abcdef0"),
            mac_address: Some("00:11:22:33:44:55"),
        });
    }

    rows.push(Seed {
        case: "every other stored member, no multi-az",
        multi_az: None,
        staging_account: Some("222222222222"),
        tags: &[("env", "prod")],
        instance_id: Some("i-00fedcba9876543210"),
        mac_address: Some("aa:bb:cc:dd:ee:ff"),
    });

    rows
}

/// `^s-[0-9a-zA-Z]{17}$`: the model's `SourceServerID`, numbered so the store's key
/// order (and therefore the reported order) is the order [`seeds`] lists.
fn seeded_id(index: usize) -> String {
    format!("s-{:017}", index + 1)
}

/// Seed the store with [`seeds`], returning a router over it and the id of each row.
async fn seeded_router() -> (MultiServiceRouter, Vec<(Seed, String)>) {
    let (router, engine) = drs_with_engine();
    initialize(&router).await;

    let rows: Vec<(Seed, String)> = seeds()
        .into_iter()
        .enumerate()
        .map(|(index, seed)| (seed, seeded_id(index)))
        .collect();

    {
        let store = state::service_state(&*engine).expect("the DRS store");
        let mut store = store.lock();
        for (seed, id) in &rows {
            store.source_servers.insert(
                id.clone(),
                SourceServerRecord {
                    source_server_id: id.clone(),
                    arn: engine::emulator_arn("drs", REGION, &format!("source-server/{id}")),
                    tags: seed
                        .tags
                        .iter()
                        .map(|(key, value)| (key.to_string(), value.to_string()))
                        .collect(),
                    identification_hints: seed.instance_id.map(|instance| IdentificationHints {
                        aws_instance_id: Some(instance.to_string()),
                        ..IdentificationHints::default()
                    }),
                    network_interfaces: seed
                        .mac_address
                        .map(|mac| {
                            vec![NetworkInterface {
                                mac_address: Some(mac.to_string()),
                                ..NetworkInterface::default()
                            }]
                        })
                        .unwrap_or_default(),
                    staging_account_id: seed.staging_account.map(str::to_string),
                    multi_az_enabled_type: seed.multi_az.map(str::to_string),
                },
            );
        }
    }

    (router, rows)
}

/// The reported server with `id`, from a Describe answer.
fn reported<'a>(answer: &'a Answer, id: &str) -> &'a Value {
    items(answer)
        .iter()
        .find(|item| item.get("sourceServerID").and_then(Value::as_str) == Some(id))
        .unwrap_or_else(|| panic!("expected {id} to be reported, got {answer:?}"))
}

/// Assert that `item` reports exactly what the store holds for `seed`.
fn assert_reports_stored_members(case: &str, seed: &Seed, id: &str, item: &Value) {
    let multi_az = item.get("multiAzEnabledType").and_then(Value::as_str);
    assert_eq!(
        multi_az, seed.multi_az,
        "case {case}/{}: expected multiAzEnabledType {:?} for {id}, got {multi_az:?} in {item:?}",
        seed.case, seed.multi_az
    );

    let expected_tags: Value = seed
        .tags
        .iter()
        .map(|(key, value)| ((*key).to_string(), json!(value)))
        .collect::<serde_json::Map<String, Value>>()
        .into();
    let tags = item.get("tags").cloned().unwrap_or(json!({}));
    assert_eq!(
        tags, expected_tags,
        "case {case}/{}: expected tags {expected_tags} for {id}, got {tags} in {item:?}",
        seed.case
    );

    let staging = item
        .get("stagingArea")
        .and_then(|area| area.get("stagingAccountID"))
        .and_then(Value::as_str);
    assert_eq!(
        staging, seed.staging_account,
        "case {case}/{}: expected stagingAccountID {:?} for {id}, got {staging:?} in {item:?}",
        seed.case, seed.staging_account
    );

    let instance = item
        .get("sourceProperties")
        .and_then(|properties| properties.get("identificationHints"))
        .and_then(|hints| hints.get("awsInstanceID"))
        .and_then(Value::as_str);
    assert_eq!(
        instance, seed.instance_id,
        "case {case}/{}: expected awsInstanceID {:?} for {id}, got {instance:?} in {item:?}",
        seed.case, seed.instance_id
    );

    let mac = item
        .get("sourceProperties")
        .and_then(|properties| properties.get("networkInterfaces"))
        .and_then(Value::as_array)
        .and_then(|nics| nics.first())
        .and_then(|nic| nic.get("macAddress"))
        .and_then(Value::as_str);
    assert_eq!(
        mac, seed.mac_address,
        "case {case}/{}: expected macAddress {:?} for {id}, got {mac:?} in {item:?}",
        seed.case, seed.mac_address
    );
}

/// A whole-store describe, a describe filtered down to one server, and a paginated
/// walk one server at a time all report the same stored members for every seeded
/// server — the new `multiAzEnabledType` included, present exactly when the store
/// holds it.
#[tokio::test]
async fn describe_source_servers_reports_every_stored_member() {
    let (router, rows) = seeded_router().await;

    let whole_store = call(&router, "DescribeSourceServers", &json!({})).await;
    assert_eq!(
        whole_store.status, 200,
        "whole store: expected 200, got {whole_store:?}"
    );
    assert_eq!(
        items(&whole_store).len(),
        rows.len(),
        "whole store: expected {} servers, got {whole_store:?}",
        rows.len()
    );

    for (seed, id) in &rows {
        assert_reports_stored_members(
            "whole-store describe",
            seed,
            id,
            reported(&whole_store, id),
        );

        let filtered = call(
            &router,
            "DescribeSourceServers",
            &json!({"filters": {"sourceServerIDs": [id]}}),
        )
        .await;
        assert_eq!(
            items(&filtered).len(),
            1,
            "filtered describe of {id}: expected exactly that server, got {filtered:?}"
        );
        assert_reports_stored_members("filtered describe", seed, id, reported(&filtered, id));
    }

    // One server per page: the walk must report the same members as the single-page
    // read, page boundary or not.
    let mut page_items: Vec<Value> = Vec::new();
    let mut next: Option<String> = None;
    for _ in 0..rows.len() + 1 {
        let body = match &next {
            Some(token) => json!({"maxResults": 1, "nextToken": token}),
            None => json!({"maxResults": 1}),
        };
        let page = call(&router, "DescribeSourceServers", &body).await;
        assert_eq!(page.status, 200, "paginated walk: expected 200, got {page:?}");
        page_items.extend(items(&page).iter().cloned());
        match page.member("nextToken").and_then(Value::as_str) {
            Some(token) => next = Some(token.to_string()),
            None => {
                next = None;
                break;
            }
        }
    }
    assert!(
        next.is_none(),
        "paginated walk: did not terminate after {} pages",
        rows.len() + 1
    );
    assert_eq!(
        page_items.len(),
        rows.len(),
        "paginated walk: expected {} servers, got {page_items:?}",
        rows.len()
    );
    for (seed, id) in &rows {
        let item = page_items
            .iter()
            .find(|item| item.get("sourceServerID").and_then(Value::as_str) == Some(id.as_str()))
            .unwrap_or_else(|| panic!("paginated walk: {id} was never reported: {page_items:?}"));
        assert_reports_stored_members("paginated walk", seed, id, item);
    }
}

/// Describing is a read: a second describe reports exactly what the first did, so no
/// stored member — the Multi-AZ setting included — is consumed or rewritten by being
/// reported.
#[tokio::test]
async fn describing_source_servers_changes_nothing_a_later_caller_sees() {
    let (router, rows) = seeded_router().await;

    let first = call(&router, "DescribeSourceServers", &json!({})).await;
    let second = call(&router, "DescribeSourceServers", &json!({})).await;
    assert_eq!(
        first.body, second.body,
        "two reads disagree: {first:?} then {second:?}"
    );

    for (seed, id) in &rows {
        assert_reports_stored_members("second read", seed, id, reported(&second, id));
    }
}
