// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP coverage of the Amazon S3 Storage Lens for Tables
//! configurations this service holds: the put, the read, the listing and the
//! delete.
//!
//! The rule under test: a Storage Lens configuration is a resource of its own,
//! living in the HOME REGION of the request that created it — "the Amazon Web
//! Services Region that you send the request to becomes the configuration's home
//! Region, and you can't change it later", and every other operation documents
//! "send the request to the configuration's home Region". So a put persists the
//! document it was given under the ARN this service mints for it, a read in that
//! Region rebuilds that same document (with `storageLensArn`, the one member the
//! SERVICE settles, as the minted ARN), a listing reports one summary per
//! configuration of the Region it was sent to, a delete removes it, and none of
//! them reaches a configuration of another Region.
//!
//! The table below spans what the rule generalises over: how much of the
//! document a configuration carries (the required members alone, scopes, each
//! export destination, an organization), how many metrics categories it names,
//! whether it is enabled, and the published `StorageLensConfigurationId` bounds
//! and character classes (`@length(1, 64)`, `@pattern(^[a-zA-Z0-9-_.]+$)`) its id
//! is spelled with. The recorded members are read off the model
//! (`smithy_query(query="closure",operation="PutStorageLensConfiguration")`).

use std::collections::BTreeMap;

use serde_json::{json, Map, Value};

use crate::harness::{assert_served, listed_tags, served, Emulator, Reply, ACCOUNT};

const REGION: &str = "us-east-1";

/// Another Region, for the cases about a configuration being reachable only in
/// its home Region.
const OTHER_REGION: &str = "us-west-2";

/// One configuration to put, read back and list.
struct Row {
    case: &'static str,
    id: String,
    /// The `storageLensConfiguration` document the put carries.
    document: Value,
}

/// The ARN this service must mint for `storage_lens_id` in `region`.
fn expected_arn(region: &str, storage_lens_id: &str) -> String {
    format!("arn:aws:s3tables:{region}:{ACCOUNT}:storage-lens/{storage_lens_id}")
}

/// The rows every case below drives, built around `kms_key_arn` — a key KMS
/// itself holds, so an export destination that encrypts under a customer managed
/// key names one that service answers for.
fn rows(kms_key_arn: &str) -> Vec<Row> {
    // The shortest and the longest id the model publishes, and one spelled with
    // every character class its pattern allows.
    let shortest = "a".to_string();
    let longest = "l".repeat(64);
    let every_class = "Lens.Config_2024-7".to_string();
    vec![
        Row {
            case: "the required members alone, under the shortest published id",
            id: shortest.clone(),
            document: json!({
                "id": shortest,
                "advancedMetricsCategories": ["StorageMetrics"],
                "isEnabled": false,
            }),
        },
        Row {
            case: "every metrics category and both scopes, under the longest published id",
            id: longest.clone(),
            document: json!({
                "id": longest,
                // Every value of `StorageLensMetricsCategoryType`.
                "advancedMetricsCategories": [
                    "ActivityMetrics",
                    "MaintenanceMetrics",
                    "StorageMetrics",
                ],
                "include": {
                    "tableBuckets": [
                        format!("arn:aws:s3tables:{REGION}:{ACCOUNT}:bucket/lens-included"),
                    ],
                    "regions": [REGION],
                },
                "exclude": { "regions": [OTHER_REGION] },
                "isEnabled": true,
            }),
        },
        Row {
            case: "every export destination and an organization",
            id: every_class.clone(),
            document: json!({
                "id": every_class,
                "advancedMetricsCategories": ["ActivityMetrics", "StorageMetrics"],
                "dataExport": {
                    "cloudWatchMetrics": { "isEnabled": true },
                    "s3BucketDestination": {
                        // `StorageLensOutputFormat` and
                        // `StorageLensOutputSchemaVersion`.
                        "format": "Parquet",
                        "outputSchemaVersion": "V_1",
                        "accountId": ACCOUNT,
                        "arn": "arn:aws:s3:::lens-metrics",
                        "prefix": "metrics/",
                        "encryption": { "sseAlgorithm": "AES256" },
                    },
                    "storageLensTableDestination": {
                        "isEnabled": true,
                        "encryption": {
                            "sseAlgorithm": "aws:kms",
                            "kmsKeyArn": kms_key_arn,
                        },
                    },
                },
                "isEnabled": true,
                "awsOrg": {
                    "arn": format!("arn:aws:organizations::{ACCOUNT}:organization/o-lens1234"),
                },
                // The ARN is the SERVICE's to settle, so a value the request
                // carries for it names nothing: the read must report the minted
                // one.
                "storageLensArn": "arn:aws:s3tables:us-east-1:000000000000:storage-lens/not-mine",
            }),
        },
    ]
}

/// The document a read must answer with for `document`: what was put, with
/// `storageLensArn` the ARN this service minted.
fn expected_document(document: &Value, arn: &str) -> Value {
    let mut members: Map<String, Value> = document
        .as_object()
        .expect("a configuration document is an object")
        .clone();
    members.insert("storageLensArn".to_string(), Value::String(arn.to_string()));
    Value::Object(members)
}

/// Put `document` under `id` and assert the ARN it answers with.
async fn put(emulator: &Emulator, region: &str, row: &Row) -> String {
    let put = served(
        emulator
            .put_storage_lens_configuration(region, &row.id, &json!({
                "storageLensConfiguration": row.document,
            }))
            .await,
        "PutStorageLensConfiguration",
        row.case,
    );
    let arn = put.text("arn");
    assert_eq!(
        arn,
        expected_arn(region, &row.id),
        "case {case:?}: expected the configuration's minted ARN, got {arn:?}",
        case = row.case
    );
    arn
}

/// The `storageLensConfiguration` a read of `id` answers with.
async fn read(emulator: &Emulator, region: &str, id: &str, case: &str) -> Value {
    let read = served(
        emulator.get_storage_lens_configuration(region, id).await,
        "GetStorageLensConfiguration",
        case,
    );
    read.body
        .get("storageLensConfiguration")
        .cloned()
        .unwrap_or_else(|| {
            panic!("case {case:?}: the read must answer with a configuration: {body}", body = read.body)
        })
}

/// Every summary `ListStorageLensConfigurations` reports in `region`.
async fn listed(emulator: &Emulator, region: &str, case: &str) -> Vec<Value> {
    let listing = served(
        emulator.list_storage_lens_configurations(region, &[]).await,
        "ListStorageLensConfigurations",
        case,
    );
    assert!(
        listing.body.get("nextToken").is_none(),
        "case {case:?}: a listing that fits in one page carries no nextToken: {body}",
        body = listing.body
    );
    listing.list("storageLensConfigurations")
}

/// RULE: what a read answers with is the document the put persisted, whichever
/// members it carries — with the ARN this service minted as `storageLensArn`.
#[tokio::test]
async fn a_read_answers_with_the_document_the_put_persisted() {
    let emulator = Emulator::new();
    let key = emulator.create_kms_key(REGION).await;
    for row in rows(&key) {
        let arn = put(&emulator, REGION, &row).await;
        let reported = read(&emulator, REGION, &row.id, row.case).await;
        assert_eq!(
            reported,
            expected_document(&row.document, &arn),
            "case {case:?}: expected the configuration that was put, got {reported}",
            case = row.case
        );
    }
}

/// RULE: a listing reports one summary per configuration of the Region it was
/// sent to — its home Region, its id, its ARN and whether it is enabled.
#[tokio::test]
async fn a_listing_summarises_every_configuration_of_the_region() {
    let emulator = Emulator::new();
    let key = emulator.create_kms_key(REGION).await;
    let rows = rows(&key);
    let mut expected: Vec<Value> = Vec::new();
    for row in &rows {
        let arn = put(&emulator, REGION, row).await;
        expected.push(json!({
            "homeRegion": REGION,
            "id": row.id,
            "storageLensArn": arn,
            "isEnabled": row.document["isEnabled"],
        }));
    }
    // The store is keyed by ARN, so the listing comes back in ARN order; the
    // expected rows are sorted the same way rather than in the order they were
    // put.
    expected.sort_by_key(|summary| summary["storageLensArn"].as_str().unwrap_or("").to_string());

    let reported = listed(&emulator, REGION, "every configuration").await;
    assert_eq!(
        reported, expected,
        "case \"every configuration\": expected one summary per configuration, got {reported:?}"
    );
}

/// RULE: a second put under the same id REPLACES the configuration ("or replaces
/// an existing configuration that has the same ID") rather than adding another.
#[tokio::test]
async fn a_second_put_under_one_id_replaces_the_configuration() {
    let emulator = Emulator::new();
    let case = "a replaced configuration";
    let id = "replaced.lens";
    let first = Row {
        case,
        id: id.to_string(),
        document: json!({
            "id": id,
            "advancedMetricsCategories": ["StorageMetrics"],
            "isEnabled": false,
        }),
    };
    let arn = put(&emulator, REGION, &first).await;
    let replacement = Row {
        case,
        id: id.to_string(),
        document: json!({
            "id": id,
            "advancedMetricsCategories": ["ActivityMetrics", "MaintenanceMetrics"],
            "include": { "regions": [REGION, OTHER_REGION] },
            "isEnabled": true,
        }),
    };
    let replaced_arn = put(&emulator, REGION, &replacement).await;
    assert_eq!(
        replaced_arn, arn,
        "case {case:?}: a replacement keeps the configuration's ARN, got {replaced_arn:?}"
    );

    let reported = read(&emulator, REGION, id, case).await;
    assert_eq!(
        reported,
        expected_document(&replacement.document, &arn),
        "case {case:?}: expected the replacing document, got {reported}"
    );
    let listed = listed(&emulator, REGION, case).await;
    assert_eq!(
        listed.len(),
        1,
        "case {case:?}: a replacement adds no configuration, got {listed:?}"
    );
}

/// RULE: a delete removes the configuration — a read of it is then refused with
/// the sentence this service states that class with and a listing no longer
/// carries it — and the operation is `@idempotent`, so a delete of one this
/// account does not hold leaves the same state and reports success.
#[tokio::test]
async fn a_delete_removes_the_configuration_and_repeats_without_effect() {
    let emulator = Emulator::new();
    let case = "a deleted configuration";
    let id = "deleted-lens";
    let row = Row {
        case,
        id: id.to_string(),
        document: json!({
            "id": id,
            "advancedMetricsCategories": ["StorageMetrics"],
            "isEnabled": true,
        }),
    };
    put(&emulator, REGION, &row).await;

    for attempt in ["the first delete", "the same delete again"] {
        let deleted = emulator.delete_storage_lens_configuration(REGION, id).await;
        assert_served(&deleted, "DeleteStorageLensConfiguration", attempt);
        let read = emulator.get_storage_lens_configuration(REGION, id).await;
        assert_eq!(
            read.status, 404,
            "case {attempt:?}: expected the read of a deleted configuration to be refused, got \
             {status} {body}",
            status = read.status,
            body = read.body
        );
        assert_eq!(
            read.message(),
            "The specified storage lens configuration does not exist.",
            "case {attempt:?}: expected the sentence this service states that class with"
        );
        let listed = listed(&emulator, REGION, attempt).await;
        assert!(
            listed.is_empty(),
            "case {attempt:?}: expected no configuration listed, got {listed:?}"
        );
    }
}

/// RULE: a configuration lives in its home Region: no operation sent to another
/// Region reaches it, and the same id in another Region is a configuration of
/// its own.
#[tokio::test]
async fn a_configuration_is_reachable_only_in_its_home_region() {
    let emulator = Emulator::new();
    let case = "a configuration of another Region";
    let id = "regional-lens";
    let row = Row {
        case,
        id: id.to_string(),
        document: json!({
            "id": id,
            "advancedMetricsCategories": ["StorageMetrics"],
            "isEnabled": true,
        }),
    };
    let home_arn = put(&emulator, REGION, &row).await;

    let read = emulator
        .get_storage_lens_configuration(OTHER_REGION, id)
        .await;
    assert_eq!(
        read.status, 404,
        "case {case:?}: expected a read in another Region to be refused, got {status} {body}",
        status = read.status,
        body = read.body
    );
    let elsewhere = listed(&emulator, OTHER_REGION, case).await;
    assert!(
        elsewhere.is_empty(),
        "case {case:?}: expected the listing of another Region to be empty, got {elsewhere:?}"
    );

    // The same id, put in the other Region, is a second configuration with its
    // own ARN — and the first one is untouched.
    let elsewhere_arn = put(&emulator, OTHER_REGION, &row).await;
    assert_ne!(
        elsewhere_arn, home_arn,
        "case {case:?}: expected the other Region's configuration to carry its own ARN"
    );
    let home = listed(&emulator, REGION, case).await;
    assert_eq!(
        home.len(),
        1,
        "case {case:?}: expected the home Region to still hold one configuration, got {home:?}"
    );
}

/// RULE: a put whose path and body name different configurations is refused —
/// `storageLensId` "must match the id in storageLensConfiguration" — as is a
/// listing resumed from a token this service never minted.
#[tokio::test]
async fn a_request_this_service_will_not_store_is_refused() {
    let emulator = Emulator::new();
    // (case, the id in the path, the id in the document)
    let mismatches = [
        ("another id entirely", "path-lens", "body-lens"),
        ("the same id in another case", "Lens", "lens"),
        ("the id with a trailing separator", "lens", "lens."),
    ];
    for (case, path_id, document_id) in mismatches {
        let refused = emulator
            .put_storage_lens_configuration(REGION, path_id, &json!({
                "storageLensConfiguration": {
                    "id": document_id,
                    "advancedMetricsCategories": ["StorageMetrics"],
                    "isEnabled": true,
                },
            }))
            .await;
        assert_eq!(
            refused.status, 400,
            "case {case:?}: expected the put to be refused, got {status} {body}",
            status = refused.status,
            body = refused.body
        );
        assert_eq!(
            refused.message(),
            "The storageLensId must match the id in the storage lens configuration.",
            "case {case:?}: expected the sentence this service states that class with"
        );
        let read = emulator
            .get_storage_lens_configuration(REGION, path_id)
            .await;
        assert_eq!(
            read.status, 404,
            "case {case:?}: a refused put writes nothing, got {status} {body}",
            status = read.status,
            body = read.body
        );
    }

    // A `nextToken` this service never minted names no place in the listing.
    for (case, token) in [
        ("a token that is not this service's", "not-a-token"),
        ("a token of the wrong width", "ab"),
    ] {
        let refused: Reply = emulator
            .list_storage_lens_configurations(REGION, &[("nextToken", token.to_string())])
            .await;
        assert_eq!(
            refused.status, 400,
            "case {case:?}: expected the listing to be refused, got {status} {body}",
            status = refused.status,
            body = refused.body
        );
    }
}

/// RULE: the tags a put carries are the tags `TagResource` applies, so they are
/// judged by this service's own tag-key rules before anything is stored.
#[tokio::test]
async fn the_tags_a_put_carries_are_judged_by_the_services_tag_rules() {
    let emulator = Emulator::new();
    let id = "tagged-lens";
    let document = json!({
        "id": id,
        "advancedMetricsCategories": ["StorageMetrics"],
        "isEnabled": true,
    });
    // (case, the tag map the put carries, whether this service stores it)
    let mut too_many = Map::new();
    for index in 0..=50 {
        too_many.insert(format!("key-{index}"), Value::String("v".to_string()));
    }
    let rows: Vec<(&str, Value, bool)> = vec![
        ("no tags at all", Value::Null, true),
        ("an empty tag map", json!({}), true),
        ("one tag", json!({ "owner": "analytics" }), true),
        (
            "a key reserved for the service's own use",
            json!({ "aws:created-by": "me" }),
            false,
        ),
        (
            "a key carrying a character a tag key does not take",
            json!({ "owner\tname": "analytics" }),
            false,
        ),
        // "A configuration can have up to 50 tags."
        ("fifty-one tags", Value::Object(too_many), false),
    ];
    for (case, tags, stored) in rows {
        let mut request = Map::new();
        request.insert("storageLensConfiguration".to_string(), document.clone());
        if !tags.is_null() {
            request.insert("tags".to_string(), tags);
        }
        let reply = emulator
            .put_storage_lens_configuration(REGION, id, &Value::Object(request))
            .await;
        if stored {
            assert_served(&reply, "PutStorageLensConfiguration", case);
        } else {
            assert_eq!(
                reply.status, 400,
                "case {case:?}: expected the put to be refused, got {status} {body}",
                status = reply.status,
                body = reply.body
            );
        }
    }
}

/// RULE: a Storage Lens configuration is one of the resources this service tags
/// ("for tables, table buckets, and S3 Storage Lens for Tables configurations,
/// you must have the `s3tables:TagResource` permission"), so its ARN addresses
/// the tagging operations — and the tags a put applies are the SAME set those
/// operations read and write: a put with tags replaces the whole set, an empty
/// map removes them all, and a put with none leaves them alone.
#[tokio::test]
async fn a_configurations_tags_are_the_set_the_tagging_operations_read_and_write() {
    let emulator = Emulator::new();
    let id = "tag-round-trip.lens";
    let document = json!({
        "id": id,
        "advancedMetricsCategories": ["StorageMetrics"],
        "isEnabled": true,
    });
    let put_with = |tags: Option<Value>| {
        let mut request = Map::new();
        request.insert("storageLensConfiguration".to_string(), document.clone());
        if let Some(tags) = tags {
            request.insert("tags".to_string(), tags);
        }
        Value::Object(request)
    };

    // The put's own tags, read back through the operation that reports a
    // resource's tags.
    let case = "the tags the put applied";
    let arn = served(
        emulator
            .put_storage_lens_configuration(
                REGION,
                id,
                &put_with(Some(json!({ "owner": "analytics", "tier": "gold" }))),
            )
            .await,
        "PutStorageLensConfiguration",
        case,
    )
    .text("arn");
    assert_eq!(
        listed_tags(&emulator, REGION, &arn, case).await,
        BTreeMap::from([
            ("owner".to_string(), "analytics".to_string()),
            ("tier".to_string(), "gold".to_string()),
        ]),
        "case {case:?}: expected the tags the put applied"
    );

    // `TagResource` and `UntagResource` address the configuration by that ARN.
    let case = "a tag applied through TagResource";
    assert_served(
        &emulator
            .tag_resource(REGION, &arn, &json!({ "owner": "platform" }))
            .await,
        "TagResource",
        case,
    );
    let tags = listed_tags(&emulator, REGION, &arn, case).await;
    assert_eq!(
        tags.get("owner").map(String::as_str),
        Some("platform"),
        "case {case:?}: expected the tag write to replace the value, got {tags:?}"
    );
    let case = "a tag removed through UntagResource";
    let untagged = emulator.untag_resource(REGION, &arn, &["tier"]).await;
    // `UntagResource` answers the 204 its model declares for it.
    assert_eq!(
        untagged.status, 204,
        "case {case:?}: expected UntagResource's modelled status, got {status} {body}",
        status = untagged.status,
        body = untagged.body
    );
    let tags = listed_tags(&emulator, REGION, &arn, case).await;
    assert!(
        !tags.contains_key("tier") && tags.contains_key("owner"),
        "case {case:?}: expected only the named key removed, got {tags:?}"
    );

    // A put that names no tags leaves the set alone; one that names an empty map
    // removes every tag.
    let case = "a put naming no tags";
    assert_served(
        &emulator
            .put_storage_lens_configuration(REGION, id, &put_with(None))
            .await,
        "PutStorageLensConfiguration",
        case,
    );
    let tags = listed_tags(&emulator, REGION, &arn, case).await;
    assert_eq!(
        tags.get("owner").map(String::as_str),
        Some("platform"),
        "case {case:?}: expected the resident tags to be left alone, got {tags:?}"
    );
    let case = "a put naming an empty tag map";
    assert_served(
        &emulator
            .put_storage_lens_configuration(REGION, id, &put_with(Some(json!({}))))
            .await,
        "PutStorageLensConfiguration",
        case,
    );
    let tags = listed_tags(&emulator, REGION, &arn, case).await;
    assert!(
        tags.is_empty(),
        "case {case:?}: expected every tag removed, got {tags:?}"
    );

    // And a configuration this account does not hold carries no tags to report,
    // whichever tagging operation addresses it.
    let case = "a configuration this account does not hold";
    let absent = expected_arn(REGION, "no-such.lens");
    let read = emulator.list_tags_for_resource(REGION, &absent).await;
    assert_eq!(
        read.status, 404,
        "case {case:?}: expected the read to be refused, got {status} {body}",
        status = read.status,
        body = read.body
    );
    assert_eq!(
        read.message(),
        "The specified storage lens configuration does not exist.",
        "case {case:?}: expected the sentence this service states that class with"
    );
}
