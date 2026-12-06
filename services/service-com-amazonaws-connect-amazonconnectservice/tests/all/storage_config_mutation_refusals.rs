// SPDX-License-Identifier: CC0-1.0

//! Which not-found sentence an instance-storage-config operation states, end to end over
//! HTTP through the same router the emulator serves with.
//!
//! The rule under test: the two operations that CHANGE an instance's storage
//! configuration — `UpdateInstanceStorageConfig` and
//! `DisassociateInstanceStorageConfig`, which share the URI
//! `/instance/{InstanceId}/storage-config/{AssociationId}` with the read — refuse an
//! association the addressed instance does not hold with the modelled
//! `ResourceNotFoundException` (HTTP 404, `smithy_query(query="operation",
//! operation="UpdateInstanceStorageConfig,DisassociateInstanceStorageConfig")`) carrying
//! the storage configuration's own fixed sentence, while the read of that same
//! association, and the INSTANCE lookup those mutations do first, carry the service's
//! generic one.
//!
//! It is asserted over a SET of inputs rather than one request: both mutations, every
//! form the association miss takes (never associated, the identifier a disassociation
//! retired, an association addressed under a resource type it does not store, and a label
//! this service would never have minted), and a spread of the resource types and storage
//! types the model names. Both sentences are entirely fixed, so every row also asserts
//! that no identifier the request carried comes back in the body.

use serde_json::{json, Value};
use service_com_amazonaws_connect_amazonconnectservice::ops::types::{
    INSTANCE_STORAGE_RESOURCE_TYPE_VALUES, STORAGE_TYPE_VALUES,
};

use super::harness::{connect_managed, Answer, Connect};

/// The sentence a READ of a resource this service does not hold states, written out here
/// rather than read off the implementation so the suite pins the text itself.
const RESOURCE_NOT_FOUND: &str = "Resource not found";

/// The sentence a MUTATION of a storage configuration states for an association the
/// addressed instance does not hold, written out here for the same reason.
const STORAGE_CONFIG_NOT_FOUND: &str = "Storage Config not found";

/// An identifier of the form this service mints for an association that names nothing.
const ABSENT_ASSOCIATION_ID: &str = "11111111-2222-3333-4444-555555555555";

/// An identifier of that same form that names no instance.
const ABSENT_INSTANCE_ID: &str = "99999999-8888-7777-6666-555555555555";

/// A path label of a form this service never mints, so a row also covers an association
/// identifier that could not have come from an association at all.
const UNMINTED_ASSOCIATION_LABEL: &str = "not-an-association";

/// One row of the table: a resource type whose storage is associated, and the storage
/// type that stores it. The names come from
/// `com.amazonaws.connect#InstanceStorageResourceType` and
/// `com.amazonaws.connect#StorageType`, which
/// [`the_table_names_only_modelled_resource_and_storage_types`] checks this table against.
#[derive(Debug, Clone, Copy)]
struct Case {
    resource_type: &'static str,
    storage_type: &'static str,
}

/// The table every case below is driven over: all four storage types and a spread of the
/// resource types they store, so the rule is asserted on resource types the issue never
/// cited as well as on the recorded one.
const CASES: &[Case] = &[
    Case {
        resource_type: "CALL_RECORDINGS",
        storage_type: "S3",
    },
    Case {
        resource_type: "CHAT_TRANSCRIPTS",
        storage_type: "S3",
    },
    Case {
        resource_type: "MEDIA_STREAMS",
        storage_type: "KINESIS_VIDEO_STREAM",
    },
    Case {
        resource_type: "AGENT_EVENTS",
        storage_type: "KINESIS_STREAM",
    },
    Case {
        resource_type: "CONTACT_TRACE_RECORDS",
        storage_type: "KINESIS_FIREHOSE",
    },
];

impl Connect {
    /// `AssociateInstanceStorageConfig`: `PUT /instance/{InstanceId}/storage-config`.
    async fn associate_config(&self, instance_id: &str, body: Value) -> Answer {
        self.send_answer(
            "PUT",
            &format!("/instance/{instance_id}/storage-config"),
            Some(body),
        )
        .await
    }

    /// `UpdateInstanceStorageConfig`:
    /// `POST /instance/{InstanceId}/storage-config/{AssociationId}?resourceType=…`.
    async fn update_config(
        &self,
        instance_id: &str,
        association_id: &str,
        resource_type: &str,
        body: Value,
    ) -> Answer {
        self.send_answer(
            "POST",
            &format!(
                "/instance/{instance_id}/storage-config/{association_id}?resourceType={resource_type}"
            ),
            Some(body),
        )
        .await
    }

    /// `DisassociateInstanceStorageConfig`:
    /// `DELETE /instance/{InstanceId}/storage-config/{AssociationId}?resourceType=…`.
    async fn disassociate_config(
        &self,
        instance_id: &str,
        association_id: &str,
        resource_type: &str,
    ) -> Answer {
        self.send_answer(
            "DELETE",
            &format!(
                "/instance/{instance_id}/storage-config/{association_id}?resourceType={resource_type}"
            ),
            None,
        )
        .await
    }

    /// `DescribeInstanceStorageConfig`:
    /// `GET /instance/{InstanceId}/storage-config/{AssociationId}?resourceType=…`.
    async fn describe_config(
        &self,
        instance_id: &str,
        association_id: &str,
        resource_type: &str,
    ) -> Answer {
        self.send_answer(
            "GET",
            &format!(
                "/instance/{instance_id}/storage-config/{association_id}?resourceType={resource_type}"
            ),
            None,
        )
        .await
    }
}

/// The `InstanceStorageConfig` a row sends: its `StorageType` and the one member that
/// storage type names, with values derived from the row's resource type so no two rows
/// send the same configuration.
fn storage_config(case: Case) -> Value {
    let slug = case.resource_type.to_lowercase().replace('_', "-");
    match case.storage_type {
        "S3" => json!({
            "StorageType": "S3",
            "S3Config": {
                "BucketName": format!("connect-{slug}"),
                "BucketPrefix": slug,
            },
        }),
        "KINESIS_VIDEO_STREAM" => json!({
            "StorageType": "KINESIS_VIDEO_STREAM",
            "KinesisVideoStreamConfig": {
                "Prefix": slug,
                "RetentionPeriodHours": 48,
                "EncryptionConfig": {
                    "EncryptionType": "KMS",
                    "KeyId": format!("arn:aws:kms:us-east-1:000000000000:key/{slug}"),
                },
            },
        }),
        "KINESIS_STREAM" => json!({
            "StorageType": "KINESIS_STREAM",
            "KinesisStreamConfig": {
                "StreamArn": format!("arn:aws:kinesis:us-east-1:000000000000:stream/{slug}"),
            },
        }),
        "KINESIS_FIREHOSE" => json!({
            "StorageType": "KINESIS_FIREHOSE",
            "KinesisFirehoseConfig": {
                "FirehoseArn":
                    format!("arn:aws:firehose:us-east-1:000000000000:deliverystream/{slug}"),
            },
        }),
        other => panic!("case {case:?}: the table names an unhandled storage type {other}"),
    }
}

/// The `Message` member of an answered error — the member name the model gives it.
fn message_of(body: &Value) -> String {
    body["Message"].as_str().unwrap_or_default().to_string()
}

/// Associate every row onto one instance, handing back each row's association id.
async fn associate_every_row(connect: &Connect, instance_id: &str) -> Vec<String> {
    let mut ids = Vec::new();
    for case in CASES {
        let answer = connect
            .associate_config(
                instance_id,
                json!({
                    "ResourceType": case.resource_type,
                    "StorageConfig": storage_config(*case),
                }),
            )
            .await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: expected the association to answer HTTP 200, got {} {}",
            answer.status, answer.body
        );
        ids.push(
            answer.body["AssociationId"]
                .as_str()
                .unwrap_or_else(|| {
                    panic!(
                        "case {case:?}: expected an AssociationId, got {}",
                        answer.body
                    )
                })
                .to_string(),
        );
    }
    ids
}

/// Assert `answer` is the modelled 404 carrying `expected`, and that it quotes none of
/// the identifiers the request carried.
fn assert_refusal(case: &str, answer: &Answer, expected: &str, quoted: &[&str]) {
    assert_eq!(
        answer.status, 404,
        "case {case:?}: expected HTTP 404, got {} {}",
        answer.status, answer.body
    );
    assert!(
        answer.error_code.contains("ResourceNotFoundException"),
        "case {case:?}: expected ResourceNotFoundException, got {:?} {}",
        answer.error_code,
        answer.body
    );
    let actual = message_of(&answer.body);
    assert_eq!(
        actual, expected,
        "case {case:?}: expected message {expected:?}, got {actual:?}"
    );
    for identifier in quoted {
        assert!(
            !actual.contains(identifier),
            "case {case:?}: expected the fixed sentence to quote nothing the request \
             carried, {identifier:?} is in {actual:?}"
        );
    }
}

/// The table is written by hand, so it is pinned to the model's own value lists: a row
/// naming anything else is a stale table, not a failing emulator.
#[test]
fn the_table_names_only_modelled_resource_and_storage_types() {
    for case in CASES {
        assert!(
            INSTANCE_STORAGE_RESOURCE_TYPE_VALUES.contains(&case.resource_type),
            "case {case:?}: InstanceStorageResourceType does not name {}",
            case.resource_type
        );
        assert!(
            STORAGE_TYPE_VALUES.contains(&case.storage_type),
            "case {case:?}: StorageType does not name {}",
            case.storage_type
        );
    }
}

/// Every form of association miss, on each of the two mutations, states the storage
/// configuration's own sentence — while the READ of that same miss states the service's
/// generic one.
#[tokio::test]
async fn a_mutation_of_an_association_the_instance_lacks_names_the_storage_config() {
    let connect = Connect::new();
    let (instance_id, _) = connect
        .create_instance(connect_managed("storage-config-refusals"))
        .await;
    let ids = associate_every_row(&connect, &instance_id).await;

    // One row's association is REMOVED, so its identifier is a miss of the form the
    // documented disassociate-then-mutate sequence produces.
    let retired_index = 0;
    let retired = ids[retired_index].clone();
    let removal = connect
        .disassociate_config(
            &instance_id,
            &retired,
            CASES[retired_index].resource_type,
        )
        .await;
    assert_eq!(
        removal.status, 200,
        "setup: expected the disassociation to answer HTTP 200, got {} {}",
        removal.status, removal.body
    );

    for (index, case) in CASES.iter().enumerate() {
        // The resource type of another row, which this row's association does not store.
        let other_resource_type = CASES[(index + 1) % CASES.len()].resource_type;
        let misses: Vec<(String, String, &str)> = vec![
            (
                "an association never made".to_string(),
                ABSENT_ASSOCIATION_ID.to_string(),
                case.resource_type,
            ),
            (
                "a label this service never mints".to_string(),
                UNMINTED_ASSOCIATION_LABEL.to_string(),
                case.resource_type,
            ),
            (
                "the identifier the disassociation retired".to_string(),
                retired.clone(),
                CASES[retired_index].resource_type,
            ),
            (
                "a live association under another resource type".to_string(),
                ids[index].clone(),
                other_resource_type,
            ),
        ];

        for (miss, association_id, resource_type) in misses {
            // Both mutations of the miss: the storage configuration is what is missing.
            let updated = connect
                .update_config(
                    &instance_id,
                    &association_id,
                    resource_type,
                    json!({ "StorageConfig": storage_config(*case) }),
                )
                .await;
            assert_refusal(
                &format!("{case:?} UpdateInstanceStorageConfig with {miss}"),
                &updated,
                STORAGE_CONFIG_NOT_FOUND,
                &[&association_id, &instance_id, resource_type],
            );

            let disassociated = connect
                .disassociate_config(&instance_id, &association_id, resource_type)
                .await;
            assert_refusal(
                &format!("{case:?} DisassociateInstanceStorageConfig with {miss}"),
                &disassociated,
                STORAGE_CONFIG_NOT_FOUND,
                &[&association_id, &instance_id, resource_type],
            );

            // The READ of the very same miss is the service's generic sentence: the two
            // are not interchangeable.
            let read = connect
                .describe_config(&instance_id, &association_id, resource_type)
                .await;
            assert_refusal(
                &format!("{case:?} DescribeInstanceStorageConfig with {miss}"),
                &read,
                RESOURCE_NOT_FOUND,
                &[&association_id, &instance_id, resource_type],
            );
        }
    }
}

/// The INSTANCE those mutations resolve first is a different resource, so an `InstanceId`
/// the account does not hold keeps the service's generic sentence on both of them —
/// whether the association id the request carries names something on a live instance or
/// nothing at all.
#[tokio::test]
async fn a_mutation_on_an_unknown_instance_keeps_the_generic_sentence() {
    let connect = Connect::new();
    let (instance_id, _) = connect
        .create_instance(connect_managed("storage-config-absent-instance"))
        .await;
    assert_ne!(
        instance_id, ABSENT_INSTANCE_ID,
        "the absent instance id must name no instance"
    );
    let ids = associate_every_row(&connect, &instance_id).await;

    for (index, case) in CASES.iter().enumerate() {
        for (label, association_id) in [
            ("an association of the live instance", ids[index].as_str()),
            ("an association nobody made", ABSENT_ASSOCIATION_ID),
        ] {
            let updated = connect
                .update_config(
                    ABSENT_INSTANCE_ID,
                    association_id,
                    case.resource_type,
                    json!({ "StorageConfig": storage_config(*case) }),
                )
                .await;
            assert_refusal(
                &format!("{case:?} UpdateInstanceStorageConfig on an unknown instance with {label}"),
                &updated,
                RESOURCE_NOT_FOUND,
                &[association_id, ABSENT_INSTANCE_ID],
            );

            let disassociated = connect
                .disassociate_config(ABSENT_INSTANCE_ID, association_id, case.resource_type)
                .await;
            assert_refusal(
                &format!(
                    "{case:?} DisassociateInstanceStorageConfig on an unknown instance with \
                     {label}"
                ),
                &disassociated,
                RESOURCE_NOT_FOUND,
                &[association_id, ABSENT_INSTANCE_ID],
            );
        }
    }
}

/// The refusals reach only the associations the instance does not hold: the ones it does
/// hold still update and disassociate, and the configuration each refusal was aimed at is
/// still the one the read reports.
#[tokio::test]
async fn the_associations_the_instance_holds_still_mutate() {
    let connect = Connect::new();
    let (instance_id, _) = connect
        .create_instance(connect_managed("storage-config-live-mutations"))
        .await;
    let ids = associate_every_row(&connect, &instance_id).await;

    for (index, case) in CASES.iter().enumerate() {
        let association_id = &ids[index];
        // A refused mutation first, so what follows shows it changed nothing.
        let refused = connect
            .update_config(
                &instance_id,
                ABSENT_ASSOCIATION_ID,
                case.resource_type,
                json!({ "StorageConfig": storage_config(*case) }),
            )
            .await;
        assert_refusal(
            &format!("{case:?} the refused update"),
            &refused,
            STORAGE_CONFIG_NOT_FOUND,
            &[ABSENT_ASSOCIATION_ID],
        );

        let updated = connect
            .update_config(
                &instance_id,
                association_id,
                case.resource_type,
                json!({ "StorageConfig": storage_config(*case) }),
            )
            .await;
        assert_eq!(
            updated.status, 200,
            "case {case:?}: expected the held association to update, got {} {}",
            updated.status, updated.body
        );

        let read = connect
            .describe_config(&instance_id, association_id, case.resource_type)
            .await;
        let mut expected = storage_config(*case);
        expected["AssociationId"] = json!(association_id);
        assert_eq!(
            read.body["StorageConfig"], expected,
            "case {case:?}: expected the read to report {expected}, got {}",
            read.body["StorageConfig"]
        );

        let removed = connect
            .disassociate_config(&instance_id, association_id, case.resource_type)
            .await;
        assert_eq!(
            removed.status, 200,
            "case {case:?}: expected the held association to disassociate, got {} {}",
            removed.status, removed.body
        );
    }
}
