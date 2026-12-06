// SPDX-License-Identifier: CC0-1.0

//! `DisassociateInstanceStorageConfig` — removing the storage configuration an
//! association holds, end to end over HTTP through the same router the emulator serves
//! with.
//!
//! The rules under test, each asserted over a SET of inputs rather than one request:
//!
//! * a disassociation REMOVES the configuration the association named by the request
//!   holds for its resource type, so every later read of that association reports it
//!   gone with the modelled `ResourceNotFoundException` (HTTP 404) and the list of its
//!   resource type reports nothing — for every `StorageType` the model names and a
//!   spread of the resource types they store;
//! * a removal reaches ONE association: the instance's other resource types keep the
//!   configurations they were associated with;
//! * an instance or an association that does not exist, and an association paired with
//!   another resource type, remove nothing and are refused with that same error —
//!   never a 501 — the instance miss stating the service's fixed `Resource not found`
//!   and the association miss the storage configuration's own `Storage Config not
//!   found`, since a removal is asked to CHANGE that association;
//! * once removed, the association names nothing: repeating the disassociation, reading
//!   it and updating it are all a modelled 404 — the two mutations wording it as the
//!   missing storage configuration and the read as the service's missing resource —
//!   while the resource type is free again, so associating it a second time is no
//!   longer a conflict and mints a NEW association id;
//! * the storage an attached file is kept in is published onto the chats the Connect
//!   Participant Service serves for the instance, so disassociating it withdraws
//!   attachment sharing from a chat already running, while disassociating any other
//!   resource type leaves it.

use serde_json::{json, Value};
use service_com_amazonaws_connect_amazonconnectservice::ops::types::{
    INSTANCE_STORAGE_RESOURCE_TYPE_VALUES, STORAGE_TYPE_VALUES,
};
use service_com_amazonaws_connect_amazonconnectservice::state as connect_state;
use service_com_amazonaws_connect_amazonconnectservice::state::STORAGE_TYPE_CONFIG_MEMBERS;

use super::harness::{
    connect_managed, looks_like_a_uuid, Answer, Connect, ABSENT_ID, RESOURCE_NOT_FOUND,
};

/// One row of the table: a resource type whose storage is associated and then
/// disassociated, the storage type that stores it, and whether this row's `S3Config`
/// carries the OPTIONAL `EncryptionConfig` — so the rows span both forms of it.
///
/// Every resource type appears at most once, so the whole table is associated onto one
/// instance. The names come from `com.amazonaws.connect#InstanceStorageResourceType`
/// and `com.amazonaws.connect#StorageType`, which
/// [`the_table_names_only_modelled_resource_and_storage_types`] checks this table
/// against.
#[derive(Debug, Clone, Copy)]
struct Case {
    resource_type: &'static str,
    storage_type: &'static str,
    encrypted: bool,
}

/// The table every case below is driven over: all four storage types, and a spread of
/// the resource types each of them stores.
const CASES: &[Case] = &[
    Case {
        resource_type: "CHAT_TRANSCRIPTS",
        storage_type: "S3",
        encrypted: true,
    },
    Case {
        resource_type: "ATTACHMENTS",
        storage_type: "S3",
        encrypted: false,
    },
    Case {
        resource_type: "EMAIL_MESSAGES",
        storage_type: "S3",
        encrypted: true,
    },
    Case {
        resource_type: "MEDIA_STREAMS",
        storage_type: "KINESIS_VIDEO_STREAM",
        encrypted: true,
    },
    Case {
        resource_type: "AGENT_EVENTS",
        storage_type: "KINESIS_STREAM",
        encrypted: false,
    },
    Case {
        resource_type: "CONTACT_TRACE_RECORDS",
        storage_type: "KINESIS_FIREHOSE",
        encrypted: false,
    },
];

impl Connect {
    /// `AssociateInstanceStorageConfig`: `PUT /instance/{InstanceId}/storage-config`,
    /// the resource type and the configuration in the body.
    async fn associate_storage(&self, instance_id: &str, body: Value) -> Answer {
        self.send_answer(
            "PUT",
            &format!("/instance/{instance_id}/storage-config"),
            Some(body),
        )
        .await
    }

    /// `DisassociateInstanceStorageConfig`:
    /// `DELETE /instance/{InstanceId}/storage-config/{AssociationId}?resourceType=…`.
    async fn disassociate_storage(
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
    async fn describe_storage(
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

    /// `ListInstanceStorageConfigs`:
    /// `GET /instance/{InstanceId}/storage-configs?resourceType=…`.
    async fn list_storage(&self, instance_id: &str, resource_type: &str) -> Answer {
        self.send_answer(
            "GET",
            &format!("/instance/{instance_id}/storage-configs?resourceType={resource_type}"),
            None,
        )
        .await
    }

    /// `UpdateInstanceStorageConfig`:
    /// `POST /instance/{InstanceId}/storage-config/{AssociationId}?resourceType=…`.
    async fn update_storage(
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
}

/// The `InstanceStorageConfig` a row sends: its `StorageType` and the one member that
/// storage type names, with values derived from the row's resource type and `tag`, so
/// no two rows and no two associations of a row send the same configuration.
fn storage_config(case: Case, tag: &str) -> Value {
    let slug = case.resource_type.to_lowercase().replace('_', "-");
    let encryption = json!({
        "EncryptionType": "KMS",
        "KeyId": format!("arn:aws:kms:us-east-1:000000000000:key/{slug}-{tag}"),
    });
    match case.storage_type {
        "S3" => {
            let mut s3 = json!({
                "BucketName": format!("connect-{slug}-{tag}"),
                "BucketPrefix": format!("{slug}/{tag}"),
            });
            if case.encrypted {
                s3["EncryptionConfig"] = encryption;
            }
            json!({ "StorageType": "S3", "S3Config": s3 })
        }
        "KINESIS_VIDEO_STREAM" => json!({
            "StorageType": "KINESIS_VIDEO_STREAM",
            "KinesisVideoStreamConfig": {
                "Prefix": format!("{slug}-{tag}"),
                "RetentionPeriodHours": 48,
                "EncryptionConfig": encryption,
            },
        }),
        "KINESIS_STREAM" => json!({
            "StorageType": "KINESIS_STREAM",
            "KinesisStreamConfig": {
                "StreamArn": format!("arn:aws:kinesis:us-east-1:000000000000:stream/{slug}-{tag}"),
            },
        }),
        "KINESIS_FIREHOSE" => json!({
            "StorageType": "KINESIS_FIREHOSE",
            "KinesisFirehoseConfig": {
                "FirehoseArn":
                    format!("arn:aws:firehose:us-east-1:000000000000:deliverystream/{slug}-{tag}"),
            },
        }),
        other => panic!("case {case:?}: the table names an unhandled storage type {other}"),
    }
}

/// The body an association of a row sends.
fn associate_body(case: Case, tag: &str) -> Value {
    json!({
        "ResourceType": case.resource_type,
        "StorageConfig": storage_config(case, tag),
    })
}

/// The configuration a read reports once `case` is stored under `association_id`: what
/// was sent, carrying the association's own identifier.
fn stored(case: Case, tag: &str, association_id: &str) -> Value {
    let mut expected = storage_config(case, tag);
    expected["AssociationId"] = json!(association_id);
    expected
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
            .associate_storage(instance_id, associate_body(*case, "associated"))
            .await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: expected the association to answer HTTP 200, got {} {}",
            answer.status, answer.body
        );
        let id = answer.body["AssociationId"]
            .as_str()
            .unwrap_or_else(|| {
                panic!(
                    "case {case:?}: expected an AssociationId, got {}",
                    answer.body
                )
            })
            .to_string();
        ids.push(id);
    }
    ids
}

/// The sentence a MUTATION of a storage configuration states for an association the
/// instance does not hold, written out here rather than read off the implementation so
/// the suite pins the text itself.
const STORAGE_CONFIG_NOT_FOUND: &str = "Storage Config not found";

/// Assert that `answer` is the modelled not-found refusal carrying `expected`.
fn assert_not_found_with(label: &str, answer: &Answer, expected: &str) {
    assert_eq!(
        answer.status, 404,
        "{label}: expected HTTP 404, got {} {}",
        answer.status, answer.body
    );
    assert!(
        answer.error_code.contains("ResourceNotFoundException"),
        "{label}: expected ResourceNotFoundException, got {:?} {}",
        answer.error_code,
        answer.body
    );
    let actual = message_of(&answer.body);
    assert_eq!(
        actual, expected,
        "{label}: expected message {expected:?}, got {actual:?}"
    );
}

/// Assert that `answer` is the modelled not-found refusal a READ of a missing resource
/// states: the service's one fixed sentence.
fn assert_not_found(label: &str, answer: &Answer) {
    assert_not_found_with(label, answer, RESOURCE_NOT_FOUND);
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
    for (storage_type, _, _) in STORAGE_TYPE_CONFIG_MEMBERS {
        assert!(
            CASES.iter().any(|case| case.storage_type == storage_type),
            "the table leaves the storage type {storage_type} unexercised"
        );
    }
}

/// A disassociation removes the configuration its association held: both reads stop
/// reporting it, and the instance's other resource types are untouched.
#[tokio::test]
async fn a_disassociation_removes_the_configuration_the_reads_reported() {
    let connect = Connect::new();
    let (instance_id, _) = connect
        .create_instance(connect_managed("storage-disassociate"))
        .await;
    let ids = associate_every_row(&connect, &instance_id).await;

    for (index, case) in CASES.iter().enumerate() {
        let association_id = &ids[index];
        // It was there to begin with, so what the reads report below is the removal.
        let before = connect
            .describe_storage(&instance_id, association_id, case.resource_type)
            .await;
        assert_eq!(
            before.body["StorageConfig"],
            stored(*case, "associated", association_id),
            "case {case:?}: expected the association to be readable before it is removed, \
             got {} {}",
            before.status,
            before.body
        );

        let answer = connect
            .disassociate_storage(&instance_id, association_id, case.resource_type)
            .await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: expected HTTP 200, got {} {}",
            answer.status, answer.body
        );

        let read = connect
            .describe_storage(&instance_id, association_id, case.resource_type)
            .await;
        assert_not_found(&format!("case {case:?} read after the disassociation"), &read);

        let listed = connect.list_storage(&instance_id, case.resource_type).await;
        assert_eq!(
            listed.body["StorageConfigs"],
            json!([]),
            "case {case:?}: expected the resource type to list nothing, got {}",
            listed.body["StorageConfigs"]
        );

        // The rows further down the table still hold what they were associated with: a
        // disassociation reaches one association, not the instance's other resource
        // types.
        for (other_index, other) in CASES.iter().enumerate().skip(index + 1) {
            let untouched = connect
                .describe_storage(&instance_id, &ids[other_index], other.resource_type)
                .await;
            let expected = stored(*other, "associated", &ids[other_index]);
            assert_eq!(
                untouched.body["StorageConfig"], expected,
                "case {case:?}: expected {other:?} to be untouched as {expected}, got {}",
                untouched.body["StorageConfig"]
            );
        }
    }
}

/// Nothing is removed that was never associated: an unknown instance, an unknown
/// association, and an association addressed under another resource type are all the
/// modelled not-found error, and each leaves the stored configuration readable.
#[tokio::test]
async fn an_unknown_instance_or_association_disassociates_nothing() {
    let connect = Connect::new();
    let (instance_id, _) = connect
        .create_instance(connect_managed("storage-disassociate-not-found"))
        .await;
    assert_ne!(instance_id, ABSENT_ID, "the absent id must name no instance");
    let ids = associate_every_row(&connect, &instance_id).await;

    for (index, case) in CASES.iter().enumerate() {
        let association_id = &ids[index];
        // The resource type of another row, which this association does not store.
        let other_resource_type = CASES[(index + 1) % CASES.len()].resource_type;
        let refusals = [
            (
                "an unknown instance",
                connect
                    .disassociate_storage(ABSENT_ID, association_id, case.resource_type)
                    .await,
                RESOURCE_NOT_FOUND,
            ),
            (
                "an unknown association",
                connect
                    .disassociate_storage(&instance_id, ABSENT_ID, case.resource_type)
                    .await,
                STORAGE_CONFIG_NOT_FOUND,
            ),
            (
                "an association addressed under another resource type",
                connect
                    .disassociate_storage(&instance_id, association_id, other_resource_type)
                    .await,
                STORAGE_CONFIG_NOT_FOUND,
            ),
        ];
        for (label, answer, expected) in refusals {
            assert_not_found_with(&format!("case {case:?} with {label}"), &answer, expected);
        }

        // Every refusal left the configuration the association was given — the one
        // addressed under another resource type included, so that row's own
        // configuration is still there too.
        for (other_index, other) in CASES.iter().enumerate() {
            let read = connect
                .describe_storage(&instance_id, &ids[other_index], other.resource_type)
                .await;
            let expected = stored(*other, "associated", &ids[other_index]);
            assert_eq!(
                read.body["StorageConfig"], expected,
                "case {case:?}: expected the refused disassociations to leave {other:?} as \
                 {expected}, got {}",
                read.body["StorageConfig"]
            );
        }
    }
}

/// Once removed, the association names nothing — repeating the disassociation, reading
/// it and updating it are all the modelled not-found error — while its resource type is
/// free again: associating it a second time is no conflict and mints a NEW association.
#[tokio::test]
async fn a_removed_association_names_nothing_and_frees_its_resource_type() {
    let connect = Connect::new();
    let (instance_id, _) = connect
        .create_instance(connect_managed("storage-disassociate-again"))
        .await;
    let ids = associate_every_row(&connect, &instance_id).await;

    for (index, case) in CASES.iter().enumerate() {
        let association_id = &ids[index];
        let answer = connect
            .disassociate_storage(&instance_id, association_id, case.resource_type)
            .await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: expected HTTP 200, got {} {}",
            answer.status, answer.body
        );

        let gone = [
            (
                "a repeat of the disassociation",
                connect
                    .disassociate_storage(&instance_id, association_id, case.resource_type)
                    .await,
                STORAGE_CONFIG_NOT_FOUND,
            ),
            (
                "a read of the removed association",
                connect
                    .describe_storage(&instance_id, association_id, case.resource_type)
                    .await,
                RESOURCE_NOT_FOUND,
            ),
            (
                "an update of the removed association",
                connect
                    .update_storage(
                        &instance_id,
                        association_id,
                        case.resource_type,
                        json!({ "StorageConfig": storage_config(*case, "updated") }),
                    )
                    .await,
                STORAGE_CONFIG_NOT_FOUND,
            ),
        ];
        for (label, answer, expected) in gone {
            assert_not_found_with(&format!("case {case:?} with {label}"), &answer, expected);
        }

        // The resource type stores nothing now, so associating it is a first
        // association again rather than the conflict a second one is refused with.
        let again = connect
            .associate_storage(&instance_id, associate_body(*case, "re-associated"))
            .await;
        assert_eq!(
            again.status, 200,
            "case {case:?}: expected the resource type to be free again, got {} {}",
            again.status, again.body
        );
        let new_id = again.body["AssociationId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: expected an AssociationId, got {}", again.body))
            .to_string();
        assert!(
            looks_like_a_uuid(&new_id) && &new_id != association_id,
            "case {case:?}: expected a freshly minted association id, got {new_id:?} beside \
             the removed {association_id:?}"
        );
        let read = connect
            .describe_storage(&instance_id, &new_id, case.resource_type)
            .await;
        let expected = stored(*case, "re-associated", &new_id);
        assert_eq!(
            read.body["StorageConfig"], expected,
            "case {case:?}: expected the new association to hold {expected}, got {}",
            read.body["StorageConfig"]
        );
        // And the removed identifier still names nothing.
        let stale = connect
            .describe_storage(&instance_id, association_id, case.resource_type)
            .await;
        assert_not_found(
            &format!("case {case:?} with the identifier the removal retired"),
            &stale,
        );
    }
}

/// Whether the Connect Participant Service's session for `contact_id` may share
/// attachments — what this instance's attachment storage is published onto, read out of
/// the same shared engine the handlers write.
fn attachments_shared(connect: &Connect, contact_id: &str) -> bool {
    let sessions = connect_state::chat_session_state(connect.engine())
        .expect("the shared in-memory engine carries the chat-session store");
    let store = sessions.lock();
    store
        .sessions
        .get(contact_id)
        .unwrap_or_else(|| panic!("the chat-session store holds the session of {contact_id}"))
        .attachments_shared
}

/// A live instance with its default flows, and one chat started in it: `(InstanceId,
/// ContactId)`.
async fn instance_with_a_chat(connect: &Connect, alias: &str) -> (String, String) {
    let (instance_id, _) = connect.create_instance(connect_managed(alias)).await;
    let flows = connect
        .send_answer(
            "GET",
            &format!("/contact-flows-summary/{instance_id}?contactFlowTypes=CONTACT_FLOW"),
            None,
        )
        .await;
    assert_eq!(
        flows.status, 200,
        "setup: ListContactFlows got {} {}",
        flows.status, flows.body
    );
    let flow_id = flows.body["ContactFlowSummaryList"][0]["Id"]
        .as_str()
        .unwrap_or_else(|| {
            panic!(
                "setup: the instance has a CONTACT_FLOW flow, got {}",
                flows.body
            )
        })
        .to_string();
    let started = connect
        .send_answer(
            "PUT",
            "/contact/chat",
            Some(json!({
                "InstanceId": instance_id,
                "ContactFlowId": flow_id,
                "ParticipantDetails": { "DisplayName": "Customer Pat" },
            })),
        )
        .await;
    assert_eq!(
        started.status, 200,
        "setup: StartChatContact got {} {}",
        started.status, started.body
    );
    let contact_id = started.body["ContactId"]
        .as_str()
        .unwrap_or_else(|| {
            panic!(
                "setup: StartChatContact answers a ContactId, got {}",
                started.body
            )
        })
        .to_string();
    (instance_id, contact_id)
}

/// Removing the storage an attached file is kept in withdraws attachment sharing from
/// the chats the participant service is serving for the instance — the ones already
/// running included — while removing any other resource type's storage leaves it.
#[tokio::test]
async fn disassociating_attachment_storage_withdraws_it_from_a_running_chat() {
    let connect = Connect::new();
    let (instance_id, contact_id) = instance_with_a_chat(&connect, "storage-disassociate-chat").await;
    // The resource type this rule keys on is one `InstanceStorageResourceType`
    // enumerates, so the constant the services share cannot drift from the modelled
    // value set.
    let attachments = connect_state::ATTACHMENTS_STORAGE_RESOURCE_TYPE;
    assert!(
        INSTANCE_STORAGE_RESOURCE_TYPE_VALUES.contains(&attachments),
        "expected InstanceStorageResourceType to name {attachments:?}, it names \
         {INSTANCE_STORAGE_RESOURCE_TYPE_VALUES:?}"
    );
    assert!(
        !attachments_shared(&connect, &contact_id),
        "a chat of an instance associated with no attachment storage shares no files"
    );

    let ids = associate_every_row(&connect, &instance_id).await;
    assert!(
        attachments_shared(&connect, &contact_id),
        "a chat of an instance associated with attachment storage shares files"
    );

    // Every OTHER resource type's storage goes first: none of them is where an attached
    // file is kept, so the running chat still shares files.
    for (index, case) in CASES.iter().enumerate() {
        if case.resource_type == attachments {
            continue;
        }
        let answer = connect
            .disassociate_storage(&instance_id, &ids[index], case.resource_type)
            .await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: expected HTTP 200, got {} {}",
            answer.status, answer.body
        );
        assert!(
            attachments_shared(&connect, &contact_id),
            "case {case:?}: expected the chat to keep sharing files, the attachment storage \
             is still associated"
        );
    }

    let index = CASES
        .iter()
        .position(|case| case.resource_type == attachments)
        .expect("the table associates the attachment storage");
    let answer = connect
        .disassociate_storage(&instance_id, &ids[index], attachments)
        .await;
    assert_eq!(
        answer.status, 200,
        "expected the attachment storage to be disassociated, got {} {}",
        answer.status, answer.body
    );
    assert!(
        !attachments_shared(&connect, &contact_id),
        "expected the running chat to stop sharing files once its instance stores attached \
         files nowhere"
    );
}
