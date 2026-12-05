// SPDX-License-Identifier: CC0-1.0

//! What a data-plane write a cluster BLOCK refuses leaves behind, driven at the address the
//! control plane PUBLISHED for the domain — a signed request through the multi-service router
//! into the mounted service — so what is asserted is what a waiting client sees.
//!
//! ONE rule:
//!
//! > a write an index's own `index.blocks.*` setting refuses is refused and STORES NOTHING:
//! > the document it addressed is absent afterwards (the engine's own `found: false` read),
//! > every document the index already held is still there, the setting still reads in force on
//! > the next read of it, and clearing the setting makes the IDENTICAL write land with that
//! > document then readable.
//!
//! The rows are the engine's own registry of those blocks
//! (`state::index_blocks::INDEX_BLOCKS`) rather than a list written here, so a block added to
//! it is held to the rule: each block that covers a document WRITE is asserted refusing one,
//! and each block that covers no document write is the control whose write is served and
//! stored. Every row is driven in both forms a client writes one document in — the document
//! route and a bulk index item — because a refusal that stores nothing on one route and
//! something on the other is the same defect.
//!
//! The suite also pins what a client that waited the documented way then finds: the domain is
//! created with an access policy admitting this account's root principal, the wait is for the
//! CONDITION `DescribeDomain` reports (`Created && !Processing`, never a span), and the FIRST
//! signed request sent to the published address afterwards is served rather than refused — so
//! a client that polled until the domain published an address needs no further retry.
//!
//! The harness comes from [`super::domain_lifecycle`], the published-address helpers from
//! [`super::published_domain_address`] and the payload sender from
//! [`super::domain_rest_data_plane`]; this suite adds no second copy of any of them.

use serde_json::{json, Value};
use service_com_amazonaws_opensearch_amazonopensearchservice::state::index_blocks::{
    blocked_by, IndexBlock, Level, INDEX_BLOCKS,
};

use super::domain_lifecycle::{settled_domain, Answer, Emulator, DEFAULT_ACCESS_KEY_ID};
use super::domain_rest_data_plane::{error_type, rest_payload};
use super::published_domain_address::{at_address, published_endpoint, split_address};

/// The domain every case of this suite is served by.
const DOMAIN: &str = "refused-writes";

/// The engine release it runs: a managed release of the supported line, whose blocks below
/// are the engine's own.
const ENGINE_VERSION: &str = "OpenSearch_2.11";

/// The id of the document each index already holds when a block goes on it — what shows a
/// refused write removed nothing either.
const HELD_ID: &str = "held";

/// The id every write of a row addresses, which is the id a read then looks for.
const WRITE_ID: &str = "attempted";

/// `CreateDomain` with an access policy admitting this account's root principal for every
/// data-plane action on every path of the domain — the document a client creates a managed
/// domain with.
fn create_body() -> Value {
    let account = ::engine::emulator_account_id();
    json!({
        "DomainName": DOMAIN,
        "EngineVersion": ENGINE_VERSION,
        "ClusterConfig": { "InstanceType": "t3.small.search", "InstanceCount": 1 },
        "EBSOptions": { "EBSEnabled": true, "VolumeType": "gp3", "VolumeSize": 10 },
        "AccessPolicies": json!({
            "Version": "2012-10-17",
            "Statement": [{
                "Effect": "Allow",
                "Principal": { "AWS": format!("arn:aws:iam::{account}:root") },
                "Action": "es:*",
                "Resource": format!("arn:aws:es:us-east-1:{account}:domain/{DOMAIN}/*"),
            }],
        })
        .to_string(),
    })
}

/// One request at the PUBLISHED address, signed with the account's own credential.
async fn at_published(
    emulator: &Emulator,
    address: &str,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> Answer {
    at_address(emulator, address, DEFAULT_ACCESS_KEY_ID, method, path, body).await
}

/// Which form a client writes ONE document in: both reach the same write path, so a refusal
/// has to leave the same nothing behind on either.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Form {
    /// `PUT /{index}/_doc/{id}`, the document route.
    Document,
    /// One `index` action of a `POST /_bulk` stream, whose ITEM carries what the write earned.
    BulkItem,
}

impl Form {
    /// The name a failure reports this form by.
    fn case(self) -> &'static str {
        match self {
            Self::Document => "a document PUT",
            Self::BulkItem => "a bulk index item",
        }
    }

    /// The word the index name of a row carries for this form.
    fn slug(self) -> &'static str {
        match self {
            Self::Document => "doc",
            Self::BulkItem => "bulk",
        }
    }
}

/// The document a write of this suite carries.
fn document(case: &str) -> Value {
    json!({ "marker": case })
}

/// What one write earned: the status it was answered on and the engine's own error type and
/// reason, read from wherever that form reports them — the response itself for the document
/// route, the stream's own item for a bulk action.
#[derive(Debug)]
struct Earned {
    status: i64,
    error_type: String,
    reason: String,
}

/// Send one write of `form` into `index`, addressed at [`WRITE_ID`], and report what it
/// earned.
async fn write_one(
    emulator: &Emulator,
    address: &str,
    index: &str,
    form: Form,
    case: &str,
) -> Earned {
    match form {
        Form::Document => {
            let answer = at_published(
                emulator,
                address,
                "PUT",
                &format!("/{index}/_doc/{WRITE_ID}?refresh=true"),
                Some(document(case)),
            )
            .await;
            Earned {
                status: i64::from(answer.status),
                error_type: error_type(&answer),
                reason: answer.body["error"]["reason"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
            }
        }
        Form::BulkItem => {
            let (authority, prefix) = split_address(address);
            let lines = format!(
                "{}\n{}\n",
                json!({ "index": { "_index": index, "_id": WRITE_ID } }),
                document(case)
            );
            let answer = rest_payload(
                emulator,
                DEFAULT_ACCESS_KEY_ID,
                authority,
                "POST",
                &format!("{prefix}/_bulk"),
                lines,
            )
            .await;
            assert_eq!(
                answer.status, 200,
                "case {case}: expected the bulk stream itself to be answered, got {} with {:?}",
                answer.status, answer.body
            );
            let item = answer.body["items"][0]["index"].clone();
            Earned {
                status: item["status"].as_i64().unwrap_or_default(),
                error_type: item["error"]["type"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
                reason: item["error"]["reason"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
            }
        }
    }
}

/// Read one document of `index` by id.
async fn read_one(emulator: &Emulator, address: &str, index: &str, id: &str) -> Answer {
    at_published(emulator, address, "GET", &format!("/{index}/_doc/{id}"), None).await
}

/// Write `value` to the setting `index.{name}` of `index`, asserting the settings API took it.
async fn put_setting(emulator: &Emulator, address: &str, index: &str, name: &str, value: Value) {
    let mut body = serde_json::Map::new();
    body.insert(format!("index.{name}"), value.clone());
    let written = at_published(
        emulator,
        address,
        "PUT",
        &format!("/{index}/_settings"),
        Some(Value::Object(body)),
    )
    .await;
    assert_eq!(
        (written.status, written.body["acknowledged"].as_bool()),
        (200, Some(true)),
        "case the setting index.{name}={value:?} on {index:?}: expected 200 acknowledged, got {} \
         with {:?}",
        written.status,
        written.body
    );
}

/// What `GET /{index}/_settings?flat_settings=true` reports for `index.{name}`.
async fn reported_setting(emulator: &Emulator, address: &str, index: &str, name: &str) -> Value {
    let answer = at_published(
        emulator,
        address,
        "GET",
        &format!("/{index}/_settings?flat_settings=true"),
        None,
    )
    .await;
    assert_eq!(
        answer.status, 200,
        "case GET /{index}/_settings: expected 200, got {} with {:?}",
        answer.status, answer.body
    );
    answer.body[index]["settings"][format!("index.{name}")].clone()
}

/// Create `index` with one shard and no replica and seed the document it already holds.
async fn given_index(emulator: &Emulator, address: &str, index: &str) {
    let created = at_published(
        emulator,
        address,
        "PUT",
        &format!("/{index}"),
        Some(json!({
            "settings": { "index": { "number_of_shards": 1, "number_of_replicas": 0 } },
            "mappings": { "properties": { "marker": { "type": "keyword" } } },
        })),
    )
    .await;
    assert_eq!(
        created.status, 200,
        "case the index {index:?}: expected 200 from the create, got {} with {:?}",
        created.status, created.body
    );
    let seeded = at_published(
        emulator,
        address,
        "PUT",
        &format!("/{index}/_doc/{HELD_ID}?refresh=true"),
        Some(document("the document the index already holds")),
    )
    .await;
    assert_eq!(
        seeded.status, 201,
        "case the index {index:?}: expected the seed write to be taken, got {} with {:?}",
        seeded.status, seeded.body
    );
}

/// The blocks of the registry that cover a document WRITE, which are the rows a refusal is
/// asserted on.
fn write_blocks() -> Vec<&'static IndexBlock> {
    INDEX_BLOCKS
        .iter()
        .filter(|block| block.levels.contains(&Level::Write))
        .collect()
}

/// And the blocks that cover no document write — the controls, whose write is served.
fn open_blocks() -> Vec<&'static IndexBlock> {
    INDEX_BLOCKS
        .iter()
        .filter(|block| !block.levels.contains(&Level::Write))
        .collect()
}

/// Every setting the registry holds a block under, for a failure that has to report which
/// blocks there were.
fn registry_settings() -> Vec<&'static str> {
    INDEX_BLOCKS.iter().map(|block| block.setting).collect()
}

/// The index one row writes into: named after the block in force on it and the form of the
/// write, so no two rows share state.
fn index_name(block: &IndexBlock, form: Form) -> String {
    format!(
        "refused-{}-{}",
        block.setting.replace(['.', '_'], "-"),
        form.slug()
    )
}

/// The domain of this suite, created and waited for the documented way, and the address it
/// published.
async fn given_settled_domain(emulator: &Emulator) -> String {
    let created = emulator.create(create_body()).await;
    assert_eq!(
        created.status, 200,
        "case CreateDomain({DOMAIN:?}): expected 200, got {} with {:?}",
        created.status, created.body
    );
    // The documented wait: the CONDITION `DescribeDomain` reports, looked for again until it
    // holds rather than slept for.
    settled_domain(emulator, DOMAIN).await;
    published_endpoint(emulator, DOMAIN, "the settled domain").await
}

/// RULE: a write an index's own block refuses stores nothing — the document it addressed is
/// absent, the documents the index held are untouched, the setting still reads in force, and
/// clearing it makes the identical write land and the document readable.
#[tokio::test]
async fn a_write_a_block_refuses_leaves_the_index_exactly_as_it_was() {
    let emulator = Emulator::new();
    let address = given_settled_domain(&emulator).await;

    // The FIRST signed request a client sends to that address: a domain that reports an
    // endpoint serves the principal its own access policy admits, with no retry in between.
    let root = at_published(&emulator, &address, "GET", "/", None).await;
    assert_eq!(
        root.status, 200,
        "case \"the first signed request at the published address\": expected the domain to \
         serve the principal its access policy admits, got {} with {:?}",
        root.status, root.body
    );

    let blocks = write_blocks();
    assert!(
        !blocks.is_empty(),
        "case \"the registry\": expected at least one block covering a document write, got {:?}",
        registry_settings()
    );

    for block in blocks {
        for form in [Form::Document, Form::BulkItem] {
            let case = format!("the {:?} block refusing {}", block.setting, form.case());
            let index = index_name(block, form);
            given_index(&emulator, &address, &index).await;
            put_setting(&emulator, &address, &index, block.setting, json!(true)).await;
            assert_eq!(
                reported_setting(&emulator, &address, &index, block.setting)
                    .await
                    .as_str(),
                Some("true"),
                "case {case}: expected the settings read-back to report the block in force"
            );

            let earned = write_one(&emulator, &address, &index, form, &case).await;
            assert_eq!(
                (
                    earned.status,
                    earned.error_type.as_str(),
                    earned.reason.as_str()
                ),
                (
                    i64::from(block.status),
                    "cluster_block_exception",
                    blocked_by(&index, block).as_str()
                ),
                "case {case}: expected the block's own refusal naming the index and the block, \
                 got {earned:?}"
            );

            // It stored NOTHING: the id it addressed is absent, by the engine's own reading.
            let absent = read_one(&emulator, &address, &index, WRITE_ID).await;
            assert_eq!(
                (absent.status, absent.body["found"].as_bool()),
                (404, Some(false)),
                "case {case}: expected the refused write to leave no document at {WRITE_ID:?}, \
                 got {} with {:?}",
                absent.status,
                absent.body
            );
            // And it removed nothing: what the index already held is still there.
            let held = read_one(&emulator, &address, &index, HELD_ID).await;
            assert_eq!(
                (held.status, held.body["found"].as_bool()),
                (200, Some(true)),
                "case {case}: expected the document the index held to be untouched, got {} with \
                 {:?}",
                held.status,
                held.body
            );
            // The block is not spent by having refused: the next read of the setting reports
            // it in force, and the next identical write earns the same refusal.
            assert_eq!(
                reported_setting(&emulator, &address, &index, block.setting)
                    .await
                    .as_str(),
                Some("true"),
                "case {case}: expected the setting to still read in force after the refusal"
            );
            let again = write_one(&emulator, &address, &index, form, &case).await;
            assert_eq!(
                (again.status, again.reason.as_str()),
                (i64::from(block.status), blocked_by(&index, block).as_str()),
                "case {case}: expected the same refusal on the next attempt, got {again:?}"
            );

            // Clearing the setting lifts the block: the IDENTICAL write lands and the document
            // it carries is then readable.
            put_setting(&emulator, &address, &index, block.setting, Value::Null).await;
            assert!(
                reported_setting(&emulator, &address, &index, block.setting)
                    .await
                    .is_null(),
                "case {case}: expected the cleared setting to be reported by nothing"
            );
            let lifted = write_one(&emulator, &address, &index, form, &case).await;
            assert_eq!(
                (lifted.status, lifted.error_type.as_str()),
                (201, ""),
                "case {case}: expected the identical write to land once the block is cleared, \
                 got {lifted:?}"
            );
            let readable = read_one(&emulator, &address, &index, WRITE_ID).await;
            assert_eq!(
                (
                    readable.status,
                    readable.body["found"].as_bool(),
                    readable.body["_source"].clone()
                ),
                (200, Some(true), document(&case)),
                "case {case}: expected the document the write carried to read back, got {} with \
                 {:?}",
                readable.status,
                readable.body
            );
        }
    }
}

/// RULE (the control): a block that covers no document write refuses none — the same write
/// into an index carrying it is served and the document is there afterwards, so what the
/// refusals above are about is the levels each block covers and not a write path that refuses
/// while any setting is set.
#[tokio::test]
async fn a_block_covering_no_write_level_serves_the_same_write() {
    let emulator = Emulator::new();
    let address = given_settled_domain(&emulator).await;

    let blocks = open_blocks();
    assert!(
        !blocks.is_empty(),
        "case \"the registry\": expected at least one block covering no document write, got {:?}",
        registry_settings()
    );

    for block in blocks {
        for form in [Form::Document, Form::BulkItem] {
            let case = format!("the {:?} block serving {}", block.setting, form.case());
            let index = index_name(block, form);
            given_index(&emulator, &address, &index).await;
            put_setting(&emulator, &address, &index, block.setting, json!(true)).await;

            let earned = write_one(&emulator, &address, &index, form, &case).await;
            assert_eq!(
                (earned.status, earned.error_type.as_str()),
                (201, ""),
                "case {case}: expected a write at a level this block does not cover to be \
                 served, got {earned:?}"
            );
            // Read back with the setting cleared, because one of these blocks covers the READ
            // of a document: what the row is about is what the WRITE stored.
            put_setting(&emulator, &address, &index, block.setting, Value::Null).await;
            let stored = read_one(&emulator, &address, &index, WRITE_ID).await;
            assert_eq!(
                (stored.status, stored.body["_source"].clone()),
                (200, document(&case)),
                "case {case}: expected the served write to have stored its document, got {} with \
                 {:?}",
                stored.status,
                stored.body
            );
        }
    }
}
