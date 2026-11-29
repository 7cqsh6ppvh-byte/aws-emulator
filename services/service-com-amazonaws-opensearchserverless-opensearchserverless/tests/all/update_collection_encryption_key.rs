// SPDX-License-Identifier: CC0-1.0

//! The encryption key a collection reports, over every shape that models it — including
//! `UpdateCollectionDetail$kmsKeyArn`, the member an accepted update reports it on.
//!
//! Every case drives the real request path — `MultiServiceRouter::dispatch` with `POST /`,
//! `X-Amz-Target: OpenSearchServerless.<Operation>` and an `awsJson1_0` body — through the
//! harness `collection_lifecycle` owns.
//!
//! The rule under test: a collection's `kmsKeyArn` is a property of the STORED collection —
//! "the ARN of the Amazon Web Services KMS key used to encrypt the collection" — so every
//! shape that models it reports the one the record holds: the create detail, the read, the
//! listing row and the detail an accepted update answers with. An update applies the members
//! it NAMES, so one naming `encryptionConfig` re-keys the collection and one that does not
//! leaves the key where it was.
//!
//! The rows span where the collection's key came from (the request's `encryptionConfig` with
//! the AWS-owned key, that config with a customer managed key, and an `encryption` security
//! policy covering the collection's name) and what the update writes (the record's own
//! metadata, the member that reconfigures the collection, and an `encryptionConfig` naming
//! each half of the pair).

use std::time::Duration;

use serde_json::{json, Value};

use crate::collection_lifecycle::{at, call, emulator, text, ACCOUNT, CLIENT_ERROR};

/// How many times a read looks again for the `CREATING -> ACTIVE` transition the clock owes
/// a created collection, and how long one look waits. Generous for the span it is owed in,
/// while one look is short, so a collection that has settled is seen to have settled at
/// once.
const SETTLE_ATTEMPTS: usize = 400;
const SETTLE_PAUSE: Duration = Duration::from_millis(25);

/// The `CollectionDetail` the collection `id` reads back as, looked for again until it
/// reports `ACTIVE` — the status `UpdateCollection` is accepted in.
async fn active_detail(
    router: &smithy_server_runtime::MultiServiceRouter,
    case: &str,
    id: &str,
) -> Value {
    for _ in 0..SETTLE_ATTEMPTS {
        let (status, code, answer) = call(router, "BatchGetCollection", json!({ "ids": [id] })).await;
        assert_eq!(
            status, 200,
            "case {case}: expected 200 from the settling read, got {status} {code} with {answer}"
        );
        let detail = at(&answer, "collectionDetails")
            .as_array()
            .and_then(|details| details.first())
            .cloned()
            .unwrap_or(Value::Null);
        if text(&detail, "status") == "ACTIVE" {
            return detail;
        }
        tokio::time::sleep(SETTLE_PAUSE).await;
    }
    panic!("case {case}: the collection {id} never reached ACTIVE");
}

/// The `kmsKeyArn` a collection encrypted with an AWS-owned key reports, from this
/// service's own constant for it.
use service_com_amazonaws_opensearchserverless_opensearchserverless::state::AWS_OWNED_KEY;

/// A customer managed KMS key ARN of the form `EncryptionConfig$kmsKeyArn` takes.
fn customer_key() -> String {
    format!("arn:aws:kms:us-east-1:{ACCOUNT}:key/1234abcd-12ab-34cd-56ef-1234567890ab")
}

/// A SECOND customer managed key, so a row can re-key a collection onto a key it did not
/// start on.
fn rotated_key() -> String {
    format!("arn:aws:kms:us-east-1:{ACCOUNT}:key/fedcba98-76fe-54dc-32ba-0987654321fe")
}

/// One case of the table: where the collection's key comes from, what update lands on it,
/// and the key it must report before and after that update.
struct Row {
    case: &'static str,
    name: &'static str,
    /// The `encryptionConfig` the create names, or `None` for a collection an `encryption`
    /// security policy encrypts instead.
    encryption: Option<Value>,
    /// The key every shape must report once the create has answered.
    expected: String,
    /// The update that lands on the collection afterwards.
    update: Value,
    /// The key every shape must report once that update has been applied.
    after_update: String,
}

#[tokio::test]
async fn every_shape_that_models_the_encryption_key_reports_the_collections_own() {
    let router = emulator();

    // An `encryption` security policy covering one name, so the third row's collection is
    // encrypted by a policy rather than by its own request.
    let (status, code, answer) = call(
        &router,
        "CreateSecurityPolicy",
        json!({
            "type": "encryption",
            "name": "enc-policy-encrypted",
            "policy": json!({
                "Rules": [{
                    "ResourceType": "collection",
                    "Resource": ["collection/policy-encrypted"],
                }],
                "KmsARN": customer_key(),
            })
            .to_string(),
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "setup the encryption policy: expected 200, got {status} {code} with {answer}"
    );

    // (case, the collection's name, the `encryptionConfig` its create names, the key it must
    // then report, the update that lands on it afterwards, the key it must report after
    // that update).
    let cases: Vec<Row> = vec![
        Row {
            case: "the AWS-owned key, with a metadata update",
            name: "aws-owned-key",
            encryption: Some(json!({ "aWSOwnedKey": true })),
            expected: AWS_OWNED_KEY.to_string(),
            update: json!({ "description": "written after the create" }),
            after_update: AWS_OWNED_KEY.to_string(),
        },
        Row {
            case: "a customer managed key, with a reconfiguring update",
            name: "customer-key",
            encryption: Some(json!({ "kmsKeyArn": customer_key() })),
            expected: customer_key(),
            update: json!({ "vectorOptions": { "ServerlessVectorAcceleration": "ENABLED" } }),
            after_update: customer_key(),
        },
        Row {
            case: "a key an encryption policy assigns, re-keyed onto another customer key",
            name: "policy-encrypted",
            encryption: None,
            expected: customer_key(),
            update: json!({ "encryptionConfig": { "kmsKeyArn": rotated_key() } }),
            after_update: rotated_key(),
        },
        Row {
            case: "a customer managed key, re-keyed onto the AWS-owned one",
            name: "rekeyed-to-aws-owned",
            encryption: Some(json!({ "kmsKeyArn": customer_key() })),
            expected: customer_key(),
            update: json!({ "encryptionConfig": { "aWSOwnedKey": true } }),
            after_update: AWS_OWNED_KEY.to_string(),
        },
    ];

    for Row {
        case,
        name,
        encryption,
        expected,
        update,
        after_update,
    } in cases
    {
        let mut request = json!({ "name": name });
        if let Some(encryption) = encryption {
            request["encryptionConfig"] = encryption;
        }
        let (status, code, answer) = call(&router, "CreateCollection", request).await;
        assert_eq!(
            status, 200,
            "case {case}: expected the create accepted, got {status} {code} with {answer}"
        );
        let created = at(&answer, "createCollectionDetail").clone();
        assert_eq!(
            text(&created, "kmsKeyArn"),
            expected,
            "case {case}: the create must report the key the collection is encrypted with, \
             got {created}"
        );
        let id = text(&created, "id");

        // The read and the listing row report that same key, once the collection has
        // settled into the status an update is accepted in.
        let read = active_detail(&router, case, &id).await;
        assert_eq!(
            text(&read, "kmsKeyArn"),
            expected,
            "case {case}: a read must report the stored key, got {read}"
        );

        let (status, code, answer) = call(&router, "ListCollections", json!({})).await;
        assert_eq!(
            status, 200,
            "case {case} listed: expected 200, got {status} {code} with {answer}"
        );
        let row = at(&answer, "collectionSummaries")
            .as_array()
            .and_then(|rows| rows.iter().find(|row| text(row, "id") == id).cloned())
            .unwrap_or(Value::Null);
        assert_eq!(
            text(&row, "kmsKeyArn"),
            expected,
            "case {case}: a listing row must report the stored key, got {row}"
        );

        // ... and so does the detail an accepted update answers with: `kmsKeyArn` is one of
        // the members `UpdateCollectionDetail` models (`smithy_query(query="shape",
        // shape="UpdateCollectionDetail")`), and it reports the key the record holds AFTER
        // the members this request named were applied.
        let mut update = update;
        update["id"] = json!(&id);
        let (status, code, answer) = call(&router, "UpdateCollection", update.clone()).await;
        assert_eq!(
            status, 200,
            "case {case} updated: expected 200, got {status} {code} with {answer}"
        );
        let updated = at(&answer, "updateCollectionDetail").clone();
        assert_eq!(
            text(&updated, "kmsKeyArn"),
            after_update,
            "case {case}: the update must report the key the collection is encrypted with \
             once it has been applied, got {updated}"
        );

        // The read agrees with it, which is what makes the update a write rather than an
        // answer: a member the request did not name left the key where it was, and an
        // `encryptionConfig` it did name moved it.
        let after = active_detail(&router, case, &id).await;
        assert_eq!(
            text(&after, "kmsKeyArn"),
            after_update,
            "case {case}: a read after the update must report the same key, got {after}"
        );
        assert_eq!(
            at(&after, "kmsKeyArn"),
            at(&updated, "kmsKeyArn"),
            "case {case}: the update and the read cannot report different keys, got {updated} \
             beside {after}"
        );
    }
}

#[tokio::test]
async fn an_encryption_config_that_names_no_key_is_refused_rather_than_dropped() {
    let router = emulator();

    let (status, code, answer) = call(
        &router,
        "CreateCollection",
        json!({
            "name": "refused-rekey",
            "encryptionConfig": { "kmsKeyArn": customer_key() },
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "setup: expected the create accepted, got {status} {code} with {answer}"
    );
    let id = text(&answer, "createCollectionDetail.id");
    active_detail(&router, "the settled collection", &id).await;

    // `EncryptionConfig` models both members as optional, so a config can arrive naming
    // neither — which states no encryption setting at all. The rows below are the forms
    // that reach the handler: an empty structure, and one whose `aWSOwnedKey` is false.
    for (case, config) in [
        ("an empty encryptionConfig", json!({})),
        ("aWSOwnedKey: false and no key", json!({ "aWSOwnedKey": false })),
    ] {
        let (status, code, answer) = call(
            &router,
            "UpdateCollection",
            json!({ "id": &id, "encryptionConfig": config }),
        )
        .await;
        assert_eq!(
            (status, code.as_str()),
            (CLIENT_ERROR, "ValidationException"),
            "case {case}: expected it refused as invalid input, got {status} {code} with \
             {answer}"
        );
    }

    // The refusals wrote nothing: the collection still reports the key it was created with.
    let detail = active_detail(&router, "the unchanged collection", &id).await;
    assert_eq!(
        text(&detail, "kmsKeyArn"),
        customer_key(),
        "case the unchanged collection: a refused update must leave the key where it was, \
         got {detail}"
    );
}
