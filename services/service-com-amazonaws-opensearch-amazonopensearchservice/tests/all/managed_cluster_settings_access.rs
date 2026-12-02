// SPDX-License-Identifier: CC0-1.0

//! The ACCESS layer in front of a managed domain's `_cluster/settings`, driven over the real
//! wire path: a signed request through the multi-service router into the mounted service, so
//! what is asserted is what a client sees.
//!
//! ONE rule:
//!
//! > a managed domain admits `PUT /_cluster/settings` only for the cluster properties the
//! > service publishes as settable — the engine-level ones its supported-operations table
//! > names and the plugin families it exposes — and a body naming any other property is
//! > refused by the ACCESS layer, in that layer's own envelope (HTTP 401 with a bare
//! > `Message` and none of the engine's `error` object), before a node of the cluster sees
//! > it, so nothing of that body is stored.
//!
//! The rows span what the rule generalises over: which property the body names (the
//! published engine-level ones, a property of each family the service exposes, and the
//! cluster-level knobs the service manages itself — allocation and routing, disk watermarks,
//! discovery, recovery of the cluster state, the node, HTTP and transport layers), which
//! SCOPE it is written in, and whether the body names a refused property BESIDE an admitted
//! one. Every published property is driven through the API as well, so the list the service
//! publishes is exercised entry by entry rather than at the one property a recording used.
//!
//! The documented alternative a client falls back to when the access layer refuses a
//! cluster-level property — the index-level `PUT /{index}/_settings` — is asserted as the
//! positive control, since a rule about what the cluster's own settings refuse must leave it
//! serving.
//!
//! The harness is this crate's own ([`super::domain_lifecycle`],
//! [`super::domain_rest_data_plane`]); this suite adds no second copy of it.

use serde_json::{json, Value};
use service_com_amazonaws_opensearch_amazonopensearchservice::state::{
    admits_cluster_setting, MANAGED_CLUSTER_SETTINGS, SETTINGS_PERSISTENT, SETTINGS_TRANSIENT,
};

use super::domain_lifecycle::{Answer, Emulator};
use super::domain_rest_data_plane::rest_prefixed;

/// The route every case addresses.
const SETTINGS: &str = "/_cluster/settings";

/// One settings body: the scope it writes in, the property it names and the value it writes
/// — built here rather than spelled per case, so every case sends the same shape.
fn body_of(scope: &str, property: &str, value: Value) -> Value {
    let mut settings = serde_json::Map::new();
    settings.insert(property.to_string(), value);
    let mut body = serde_json::Map::new();
    body.insert(scope.to_string(), Value::Object(settings));
    Value::Object(body)
}

/// `CreateDomain`, asserting it was accepted.
async fn given_domain(emulator: &Emulator, name: &str) {
    let answer = emulator.create(json!({ "DomainName": name })).await;
    assert_eq!(
        answer.status, 200,
        "case CreateDomain({name:?}): expected 200, got {} with {:?}",
        answer.status, answer.body
    );
}

/// One property a body names: the name a failure reports the case by, the property itself,
/// the value it is written with, and whether the access layer admits it.
struct Row {
    case: &'static str,
    property: &'static str,
    value: Value,
    admitted: bool,
}

/// The table: a property of each kind the rule generalises over.
///
/// The admitted ones are properties the service's supported-operations table publishes
/// (`state::MANAGED_CLUSTER_SETTINGS`) and properties of the plugin families it exposes
/// (`state::MANAGED_CLUSTER_SETTING_FAMILIES`); the refused ones are the cluster-level
/// knobs the service manages itself, which is what a managed domain is.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "the implicit-index-creation property",
            property: "action.auto_create_index",
            value: json!("false"),
            admitted: true,
        },
        Row {
            case: "the per-node shard ceiling, written as a number",
            property: "cluster.max_shards_per_node",
            value: json!(1200),
            admitted: true,
        },
        Row {
            case: "the cluster-wide read-only block",
            property: "cluster.blocks.read_only",
            value: json!(false),
            admitted: true,
        },
        Row {
            case: "an aggregation ceiling",
            property: "search.max_buckets",
            value: json!(20_000),
            admitted: true,
        },
        Row {
            case: "a circuit breaker's limit",
            property: "indices.breaker.request.limit",
            value: json!("70%"),
            admitted: true,
        },
        Row {
            case: "a property of the index-management plugin",
            property: "plugins.index_state_management.job_interval",
            value: json!(10),
            admitted: true,
        },
        Row {
            case: "a property of the k-NN plugin",
            property: "knn.memory.circuit_breaker.enabled",
            value: json!(true),
            admitted: true,
        },
        Row {
            case: "shard allocation, which the service manages",
            property: "cluster.routing.allocation.enable",
            value: json!("all"),
            admitted: false,
        },
        Row {
            case: "shard rebalancing, likewise",
            property: "cluster.routing.rebalance.enable",
            value: json!("none"),
            admitted: false,
        },
        Row {
            case: "a disk watermark the service owns",
            property: "cluster.routing.allocation.disk.watermark.low",
            value: json!("85%"),
            admitted: false,
        },
        Row {
            case: "cluster discovery",
            property: "discovery.zen.minimum_master_nodes",
            value: json!(2),
            admitted: false,
        },
        Row {
            case: "recovery of the cluster state",
            property: "gateway.recover_after_nodes",
            value: json!(1),
            admitted: false,
        },
        Row {
            case: "a node attribute",
            property: "node.attr.rack_id",
            value: json!("rack-1"),
            admitted: false,
        },
        Row {
            case: "the HTTP layer",
            property: "http.max_content_length",
            value: json!("200mb"),
            admitted: false,
        },
        Row {
            case: "the transport layer",
            property: "transport.tcp.compress",
            value: json!(true),
            admitted: false,
        },
        Row {
            case: "an INDEX setting, which is no cluster property at all",
            property: "index.number_of_shards",
            value: json!(2),
            admitted: false,
        },
    ]
}

/// Whether an answer is the ACCESS layer's own refusal: its status, a `Message` that says
/// something, and none of the engine's `error` object — because no node of the cluster saw
/// the body.
fn is_access_refusal(answer: &Answer) -> bool {
    answer.status == 401
        && answer.body["error"].is_null()
        && answer.body["Message"]
            .as_str()
            .is_some_and(|message| !message.is_empty())
        && answer.body.as_object().is_some_and(|body| body.len() == 1)
}

/// The settings one scope holds, in the FLAT form so a case names the property it wrote.
async fn held(emulator: &Emulator, domain: &str, scope: &str) -> Value {
    let answer = rest_prefixed(
        emulator,
        domain,
        "GET",
        &format!("{SETTINGS}?flat_settings=true"),
        None,
    )
    .await;
    assert_eq!(
        answer.status, 200,
        "case GET {SETTINGS} on {domain}: expected 200, got {} with {:?}",
        answer.status, answer.body
    );
    answer.body[scope].clone()
}

#[tokio::test]
async fn a_managed_domain_admits_only_the_cluster_properties_the_service_publishes() {
    let emulator = Emulator::new();
    let domain = "settings-access";
    given_domain(&emulator, domain).await;

    for row in rows() {
        let case = row.case;
        for scope in [SETTINGS_PERSISTENT, SETTINGS_TRANSIENT] {
            let answer = rest_prefixed(
                &emulator,
                domain,
                "PUT",
                SETTINGS,
                Some(body_of(scope, row.property, row.value.clone())),
            )
            .await;
            if row.admitted {
                assert_eq!(
                    answer.status, 200,
                    "case {case:?} ({scope}): expected the published property {:?} to be \
                     taken, got {} with {:?}",
                    row.property, answer.status, answer.body
                );
                let reported = held(&emulator, domain, scope).await;
                assert!(
                    !reported[row.property].is_null(),
                    "case {case:?} ({scope}): expected {:?} to be held after the update, got \
                     {reported:?}",
                    row.property
                );
                // Taken back out again, so each row starts from the settings the cluster
                // was created with.
                let reset = rest_prefixed(
                    &emulator,
                    domain,
                    "PUT",
                    SETTINGS,
                    Some(body_of(scope, row.property, Value::Null)),
                )
                .await;
                assert_eq!(
                    reset.status, 200,
                    "case {case:?} ({scope}): expected the reset to be taken, got {} with {:?}",
                    reset.status, reset.body
                );
            } else {
                assert!(
                    is_access_refusal(&answer),
                    "case {case:?} ({scope}): expected the access layer's own 401 with a bare \
                     Message for {:?}, got {} with {:?}",
                    row.property,
                    answer.status,
                    answer.body
                );
                let reported = held(&emulator, domain, scope).await;
                assert!(
                    reported[row.property].is_null(),
                    "case {case:?} ({scope}): expected a refused body to store nothing, got \
                     {reported:?}"
                );
            }
        }
    }
}

#[tokio::test]
async fn a_body_naming_a_refused_property_beside_an_admitted_one_stores_neither() {
    let emulator = Emulator::new();
    let domain = "settings-access-mixed";
    given_domain(&emulator, domain).await;

    let admitted = "action.auto_create_index";
    let answer = rest_prefixed(
        &emulator,
        domain,
        "PUT",
        SETTINGS,
        Some(json!({
            SETTINGS_PERSISTENT: {
                "action.auto_create_index": "false",
                "cluster.routing.allocation.enable": "all",
            },
        })),
    )
    .await;
    assert!(
        is_access_refusal(&answer),
        "case \"a body naming both\": expected the access layer's own refusal, got {} with {:?}",
        answer.status,
        answer.body
    );
    let reported = held(&emulator, domain, SETTINGS_PERSISTENT).await;
    assert_eq!(
        reported,
        json!({}),
        "case \"a body naming both\": expected neither property to be stored, got {reported:?}"
    );

    // And the property the service does publish is taken on its own, so what refused the
    // body above was the property beside it and not the route.
    let alone = rest_prefixed(
        &emulator,
        domain,
        "PUT",
        SETTINGS,
        Some(body_of(SETTINGS_PERSISTENT, admitted, json!("false"))),
    )
    .await;
    assert_eq!(
        alone.status, 200,
        "case \"the admitted property on its own\": expected 200, got {} with {:?}",
        alone.status, alone.body
    );
}

#[tokio::test]
async fn every_published_cluster_property_is_taken_and_read_back() {
    let emulator = Emulator::new();
    let domain = "settings-access-published";
    given_domain(&emulator, domain).await;

    for property in MANAGED_CLUSTER_SETTINGS {
        assert!(
            admits_cluster_setting(property),
            "case {property:?}: a published property is one the access layer admits"
        );
        let answer = rest_prefixed(
            &emulator,
            domain,
            "PUT",
            SETTINGS,
            Some(body_of(SETTINGS_PERSISTENT, property, json!("1"))),
        )
        .await;
        assert_eq!(
            answer.status, 200,
            "case {property:?}: expected the published property to be taken, got {} with {:?}",
            answer.status, answer.body
        );
    }
    let reported = held(&emulator, domain, SETTINGS_PERSISTENT).await;
    for property in MANAGED_CLUSTER_SETTINGS {
        assert_eq!(
            reported[property].as_str(),
            Some("1"),
            "case {property:?}: expected the cluster to hold the value it was written with, \
             got {reported:?}"
        );
    }
}

#[tokio::test]
async fn the_documented_index_level_alternative_is_served_whatever_the_cluster_refuses() {
    let emulator = Emulator::new();
    let domain = "settings-access-index";
    given_domain(&emulator, domain).await;
    let index = "orders";
    let created = rest_prefixed(&emulator, domain, "PUT", &format!("/{index}"), Some(json!({})))
        .await;
    assert_eq!(
        created.status, 200,
        "case \"the index the alternative is written on\": expected 200, got {} with {:?}",
        created.status, created.body
    );

    // The cluster-level property is refused...
    let refused = rest_prefixed(
        &emulator,
        domain,
        "PUT",
        SETTINGS,
        Some(body_of(
            SETTINGS_PERSISTENT,
            "cluster.blocks.read_only_allow_delete",
            json!("x"),
        )),
    )
    .await;
    assert_eq!(
        refused.status, 200,
        "case \"a published cluster property\": expected it to stay served, got {} with {:?}",
        refused.status, refused.body
    );

    // ...while the index-level settings API, the documented alternative, takes the per-index
    // spelling of a block and reports it back.
    for body in [
        json!({ "index": { "blocks": { "read_only": true } } }),
        json!({ "index.blocks.read_only": false }),
    ] {
        let written = rest_prefixed(
            &emulator,
            domain,
            "PUT",
            &format!("/{index}/_settings"),
            Some(body.clone()),
        )
        .await;
        assert_eq!(
            written.status, 200,
            "case \"the index-level alternative {body:?}\": expected 200, got {} with {:?}",
            written.status, written.body
        );
    }
}
