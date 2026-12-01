// SPDX-License-Identifier: CC0-1.0

//! The WORDING of the not-found refusal the three tagging operations answer for
//! an ARN no stored resource carries, driven over the wire (restJson1) through
//! the same router the emulator boots.
//!
//! The RULE under test: the sentence names the KIND of resource the ARN named,
//! not the operation that refused — a tagging call on an ARN of a kind this
//! service mints answers exactly the sentence that kind's own reader answers, so
//! one vanished resource reads identically however a client reached it, while an
//! ARN naming no kind of this service keeps the generic sentence the model
//! documents `ResourceNotFoundException` with.
//!
//! The table spans the whole class rather than one recorded call: every kind this
//! service mints, each at its own depth of the ownership chain, with the expected
//! sentence READ OFF that kind's own reader in the same store rather than copied
//! into this file — crossed with a bundle that was created and deleted and a
//! chain no create ever minted, and with the ARNs that name no kind here (this
//! service's namespace with a kind it does not have, and another service's ARN).
//! Each row runs through all three tagging operations, which share one lookup.

use serde_json::{json, Value};

use crate::app_bundle_ingestion_lifecycle::{arn_of, encode, unknown_uuid, Answer, Emulator};
use crate::pagination_token_lifetime::message;
use crate::resource_tags::{list_tags, tag_list, tag_resource, untag_resource};

/// The sentence `ResourceNotFoundException`'s own documentation states, which is
/// what an ARN naming no kind of this service is refused with — from
/// `smithy_query(query="shape", shape="ResourceNotFoundException")`.
const GENERIC_MESSAGE: &str = "The specified resource does not exist.";

/// The sentence `answer` states, read through the harness's own `message` reader
/// after checking the answer is the modelled refusal (HTTP 404
/// `ResourceNotFoundException`).
fn refused_message(answer: &Answer, case: &str) -> String {
    assert_eq!(
        answer.status, 404,
        "case {case:?}: expected HTTP 404, got {} with body {}",
        answer.status, answer.body
    );
    assert_eq!(
        answer.error_code(),
        "ResourceNotFoundException",
        "case {case:?}: expected ResourceNotFoundException, got {}",
        answer.body
    );
    message(answer)
}

/// An `appfabric` ARN for `resource`, in the account, Region and partition every
/// ARN this emulator mints carries — so an ARN built here is in this service's
/// namespace exactly as a minted one is.
fn appfabric_arn(resource: &str) -> String {
    format!("arn:aws:appfabric:us-east-1:000000000000:{resource}")
}

/// An `auditLog` processing configuration, over the model's own closed enums.
fn processing() -> Value {
    json!({"auditLog": {"schema": "ocsf", "format": "json"}})
}

/// An `auditLog` destination configuration delivering to an S3 bucket.
fn s3_destination() -> Value {
    json!({"auditLog": {"destination": {"s3Bucket": {"bucketName": "audit-logs-bucket"}}}})
}

/// A live bundle holding a live ingestion and a live ingestion destination, as
/// their ARNs — the chain the READERS below are called under, so each reader
/// refuses at the level the row is about rather than at a missing parent.
async fn live_chain(emulator: &Emulator) -> (String, String, String) {
    let bundle = arn_of(
        &emulator.create_app_bundle(json!({})).await.body,
        "appBundle",
    );
    let ingestion = arn_of(
        &emulator
            .create_ingestion(
                &bundle,
                json!({"app": "SLACK", "tenantId": "t-1", "ingestionType": "auditLog"}),
            )
            .await
            .body,
        "ingestion",
    );
    let destination = arn_of(
        &emulator
            .call(
                "POST",
                &format!(
                    "/appbundles/{}/ingestions/{}/ingestiondestinations",
                    encode(&bundle),
                    encode(&ingestion)
                ),
                Some(json!({
                    "processingConfiguration": processing(),
                    "destinationConfiguration": s3_destination(),
                })),
            )
            .await
            .body,
        "ingestionDestination",
    );
    (bundle, ingestion, destination)
}

/// RULE: for an ARN naming a kind this service mints, each tagging operation
/// answers the SAME sentence that kind's own reader answers for a resource of
/// that kind the store does not hold; for an ARN naming no kind here, each
/// answers the generic sentence.
#[tokio::test]
async fn a_tagging_refusal_states_the_sentence_of_the_kind_the_arn_named() {
    let emulator = Emulator::new();
    let (bundle, ingestion, destination) = live_chain(&emulator).await;
    let bundle_label = encode(&bundle);
    let ingestion_label = encode(&ingestion);
    let unknown = unknown_uuid();
    let other = "11111111-1111-4111-8111-111111111111";

    // A bundle that really existed and is now gone: the other way an ARN comes
    // to name nothing. Its own reader is what the row below is measured against.
    let deleted = arn_of(
        &emulator
            .create_app_bundle_in_region("eu-west-1", json!({}))
            .await
            .body,
        "appBundle",
    );
    let removed = emulator.delete_app_bundle(&deleted).await;
    assert!(
        removed.status < 300,
        "expected the bundle delete to succeed, got {} with body {}",
        removed.status,
        removed.body
    );

    // Each kind's OWN reader, called for a resource of that kind the store does
    // not hold under a live parent: the sentence every row below must match.
    let reader_sentences: Vec<(&str, String, String)> = vec![
        (
            "AppBundle",
            // Read back the bundle that was deleted, and the deleted bundle's own
            // ARN is what the tagging rows use.
            refused_message(
                &emulator.get_app_bundle(&deleted).await,
                "GetAppBundle on the deleted bundle",
            ),
            deleted.clone(),
        ),
        (
            "Ingestion",
            refused_message(
                &emulator
                    .call(
                        "GET",
                        &format!("/appbundles/{bundle_label}/ingestions/{}", encode(&unknown)),
                        None,
                    )
                    .await,
                "GetIngestion on an ingestion no create minted",
            ),
            appfabric_arn(&format!(
                "appbundle/{}/ingestion/{unknown}",
                unknown_uuid()
            )),
        ),
        (
            "IngestionDestination",
            refused_message(
                &emulator
                    .call(
                        "GET",
                        &format!(
                            "/appbundles/{bundle_label}/ingestions/{ingestion_label}\
                             /ingestiondestinations/{}",
                            encode(&unknown)
                        ),
                        None,
                    )
                    .await,
                "GetIngestionDestination on a destination no create minted",
            ),
            appfabric_arn(&format!(
                "appbundle/{unknown}/ingestion/{other}/ingestiondestination/{unknown}"
            )),
        ),
        (
            "AppAuthorization",
            refused_message(
                &emulator
                    .call(
                        "GET",
                        &format!(
                            "/appbundles/{bundle_label}/appauthorizations/{}",
                            encode(&unknown)
                        ),
                        None,
                    )
                    .await,
                "GetAppAuthorization on an authorization no create minted",
            ),
            appfabric_arn(&format!("appbundle/{unknown}/appauthorization/{other}")),
        ),
    ];

    // (case, the ARN a tagging call names, the sentence it must answer)
    let mut cases: Vec<(String, String, String)> = Vec::new();
    for (kind, sentence, arn) in &reader_sentences {
        cases.push((
            format!("an unminted {kind} ARN"),
            arn.clone(),
            sentence.clone(),
        ));
    }
    // The same bundle sentence for the colon-separated spelling of the pair, and
    // for a deleted bundle's live sibling levels — the kind is what decides, not
    // how the pair is written.
    let bundle_sentence = reader_sentences[0].1.clone();
    cases.push((
        "an app bundle ARN with a colon-separated pair".to_string(),
        appfabric_arn(&format!("appbundle:{}", unknown_uuid())),
        bundle_sentence.clone(),
    ));
    // ARNs naming no kind this service has: its own namespace with a kind it does
    // not mint, and another service's ARN.
    cases.push((
        "an appfabric ARN of a kind this service does not have".to_string(),
        appfabric_arn("widget/1"),
        GENERIC_MESSAGE.to_string(),
    ));
    cases.push((
        "an appfabric ARN whose deepest kind this service does not have".to_string(),
        appfabric_arn(&format!("appbundle/{unknown}/widget/1")),
        GENERIC_MESSAGE.to_string(),
    ));
    cases.push((
        "another service's ARN".to_string(),
        "arn:aws:s3:::some-bucket".to_string(),
        GENERIC_MESSAGE.to_string(),
    ));

    for (case, arn, expected) in cases {
        for (operation, answer) in [
            (
                "TagResource",
                tag_resource(&emulator, &arn, tag_list(&[("stage", "dead")])).await,
            ),
            ("ListTagsForResource", list_tags(&emulator, &arn).await),
            (
                "UntagResource",
                untag_resource(&emulator, &arn, &["stage"]).await,
            ),
        ] {
            let case = format!("{operation} on {case}");
            let stated = refused_message(&answer, &case);
            assert_eq!(
                stated, expected,
                "case {case:?}: expected {expected:?} for {arn:?}, got {stated:?}"
            );
            assert!(
                !stated.contains(&arn),
                "case {case:?}: the sentence must not echo the ARN, got {stated:?}"
            );
        }
    }

    // The refused calls wrote nothing: the live chain still answers its tags.
    for (case, arn) in [
        ("the bundle", &bundle),
        ("the ingestion", &ingestion),
        ("the destination", &destination),
    ] {
        let listed = list_tags(&emulator, arn).await;
        assert_eq!(
            listed.status, 200,
            "case {case:?}: expected the live resource's tags to be readable, got {} with body {}",
            listed.status, listed.body
        );
    }
}
