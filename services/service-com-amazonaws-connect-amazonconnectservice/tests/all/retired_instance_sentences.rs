// SPDX-License-Identifier: CC0-1.0

//! Which sentence an operation whose ADDRESSED RESOURCE IS an instance words its modelled
//! `ResourceNotFoundException` with, driven over HTTP through the same `MultiServiceRouter`
//! the emulator serves with.
//!
//! RULE: for an operation whose addressed resource IS an instance, a request carrying an
//! identifier this account held until a `DeleteInstance` retired it is refused with the
//! modelled `ResourceNotFoundException` (HTTP 404,
//! `smithy_query(query="operation",operation="DescribeInstance,DeleteInstance,UpdateInstanceAttribute")`)
//! whose `Message` names that instance in the sentence the ASKED OPERATION states, since
//! Connect does not word the two planes alike: the instance record's own operations state
//! `Instance <instanceId> not found` and the instance-attribute mutation states
//! `Instance not found: <instanceId>`, each with the `InstanceId` the REQUEST carried as its
//! one variable part. An identifier this account was never given is the other class and
//! states the service's fixed `Resource not found`, whichever of those operations is asked.
//!
//! The suites assert that rule over tables: every operation of the plane crossed with
//! several retired instances of one account (so a sentence has to carry the identifier the
//! request carried and no other); the same operations crossed with the forms and lengths an
//! `InstanceId` label can take for an identifier the account never held; and both classes
//! side by side in one store, where the mutation and the read of the SAME retired identifier
//! have to answer their two different sentences.

use serde_json::{json, Value};
use service_com_amazonaws_connect_amazonconnectservice::ops::types::INSTANCE_ATTRIBUTE_TYPE_VALUES;

use super::harness::{connect_managed, Connect};

/// The sentence this service states for an identifier this account never held, written out
/// here rather than read off the implementation so the suite pins the text itself.
const RESOURCE_NOT_FOUND: &str = "Resource not found";

/// The sentence the instance RECORD's own operations state for an instance this account held
/// until a delete retired it.
fn record_sentence(instance_id: &str) -> String {
    format!("Instance {instance_id} not found")
}

/// The sentence the instance-attribute MUTATION states for the same instance: the same two
/// parts in the other order, which is the point of the rule.
fn attribute_mutation_sentence(instance_id: &str) -> String {
    format!("Instance not found: {instance_id}")
}

/// One request whose addressed resource IS an instance: how it travels (the `http` bindings
/// of this service's model), and the sentence it states for a RETIRED instance.
struct Call {
    operation: String,
    method: &'static str,
    uri: String,
    body: Option<Value>,
    retired_sentence: String,
}

/// The two values a feature toggle takes, so a mutation row sends a `Value` the operation
/// accepts and is refused on the instance rather than on the parameter.
const ENABLED: &str = "true";
/// See [`ENABLED`].
const DISABLED: &str = "false";

/// Every implemented operation of this service whose addressed resource IS an instance, as a
/// request against `instance_id`: the record's read and delete, plus the attribute mutation
/// once per `InstanceAttributeType` the model declares, alternating the two values a toggle
/// takes so no row depends on one value.
fn calls_addressing_an_instance(instance_id: &str) -> Vec<Call> {
    let mut calls = vec![
        Call {
            operation: "DescribeInstance".to_string(),
            method: "GET",
            uri: format!("/instance/{instance_id}"),
            body: None,
            retired_sentence: record_sentence(instance_id),
        },
        Call {
            operation: "DeleteInstance".to_string(),
            method: "DELETE",
            uri: format!("/instance/{instance_id}"),
            body: None,
            retired_sentence: record_sentence(instance_id),
        },
    ];
    for (index, attribute_type) in INSTANCE_ATTRIBUTE_TYPE_VALUES.iter().enumerate() {
        let value = if index % 2 == 0 { ENABLED } else { DISABLED };
        calls.push(Call {
            operation: format!("UpdateInstanceAttribute {attribute_type}={value}"),
            method: "POST",
            uri: format!("/instance/{instance_id}/attribute/{attribute_type}"),
            body: Some(json!({ "Value": value })),
            retired_sentence: attribute_mutation_sentence(instance_id),
        });
    }
    calls
}

/// The `Message` member of an answered error — the member name the model gives it.
fn message_of(body: &Value) -> String {
    body["Message"].as_str().unwrap_or_default().to_string()
}

/// Drive every instance-addressing call against `instance_id` and assert each answers 404
/// `ResourceNotFoundException` with the sentence its operation states for this class of
/// identifier.
///
/// `retired` says whether this account held `instance_id` until a delete retired it, which is
/// what decides between the operation's own naming sentence and the fixed one; when the
/// sentence is the fixed one, the reply must not carry the identifier anywhere at all, which
/// is what "no variable part" means on the wire.
async fn assert_each_operation_states_its_sentence(
    connect: &Connect,
    case: &str,
    instance_id: &str,
    retired: bool,
) {
    for call in calls_addressing_an_instance(instance_id) {
        let expected = if retired {
            call.retired_sentence.clone()
        } else {
            RESOURCE_NOT_FOUND.to_string()
        };
        let answer = connect.send_answer(call.method, &call.uri, call.body).await;
        let operation = &call.operation;
        assert_eq!(
            answer.status, 404,
            "case {case:?}/{operation}: expected HTTP 404, got {} {}",
            answer.status, answer.body
        );
        assert_eq!(
            answer.error_code, "ResourceNotFoundException",
            "case {case:?}/{operation}: expected error code ResourceNotFoundException, got \
             {:?} {}",
            answer.error_code, answer.body
        );
        let actual = message_of(&answer.body);
        assert_eq!(
            actual, expected,
            "case {case:?}/{operation}: expected message {expected:?}, got {actual:?}"
        );
        // Only a label long enough not to occur inside a sentence by accident is checked for
        // being quoted back: a one-character label is a letter of the sentence itself.
        if !retired && instance_id.len() >= 4 {
            assert!(
                !answer.body.to_string().contains(instance_id),
                "case {case:?}/{operation}: this refusal quotes no identifier, got {}",
                answer.body
            );
        }
    }
}

/// RULE (the retired half): each operation of the plane names a retired instance in ITS OWN
/// sentence, and keeps naming it however often it is asked.
///
/// The rows differ along the COUNT and identity of the retired instances — several of one
/// account — crossed with every operation of the plane, so a sentence has to carry the
/// identifier the REQUEST carried and no other account identifier.
#[tokio::test]
async fn each_operation_names_a_retired_instance_in_its_own_sentence() {
    let connect = Connect::new();
    // One instance stays live throughout, so no sentence can be the only answer the plane
    // knows and no row can pass on an empty store.
    let (live_id, _) = connect
        .create_instance(connect_managed("sentencesurvivor"))
        .await;

    let mut retired: Vec<String> = Vec::new();
    for index in 0..3 {
        let (instance_id, _) = connect
            .create_instance(connect_managed(&format!("sentenceretired{index}")))
            .await;
        let deleted = connect
            .send_answer("DELETE", &format!("/instance/{instance_id}"), None)
            .await;
        assert_eq!(
            deleted.status, 200,
            "DeleteInstance of the live instance {instance_id}: got {} {}",
            deleted.status, deleted.body
        );
        retired.push(instance_id);
    }

    for (index, instance_id) in retired.iter().enumerate() {
        // Asked twice: the identifier stays retired, so neither sentence changes.
        for attempt in 0..2 {
            let case = format!("retired instance {index}, attempt {attempt}");
            assert_each_operation_states_its_sentence(&connect, &case, instance_id, true).await;
        }
        for other in retired.iter().filter(|other| *other != instance_id) {
            for sentence in [
                record_sentence(instance_id),
                attribute_mutation_sentence(instance_id),
            ] {
                assert!(
                    !sentence.contains(other.as_str()) && !sentence.contains(live_id.as_str()),
                    "case {index}: a sentence names only the identifier the request carried, \
                     got {sentence:?}"
                );
            }
        }
    }

    // Every refusal above left the live instance alone: it is still served.
    let read = connect
        .send_answer("GET", &format!("/instance/{live_id}"), None)
        .await;
    assert_eq!(
        read.body["Instance"]["Id"].as_str(),
        Some(live_id.as_str()),
        "the live instance still reads back, got {}",
        read.body
    );
}

/// RULE (the never-held half): an identifier this account was never given states the fixed
/// sentence on every operation of the plane, whatever form the label has, and the reply
/// quotes nothing the request carried.
///
/// The rows differ along the FORM and LENGTH of the identifier: the UUID shape Connect mints
/// and that shape in upper case, both ends of the identifier's modelled `@length` bound
/// (`InstanceId`, 1..100), a name, digits only and a prefix of a live instance's own
/// identifier — each crossed with every operation of the plane.
#[tokio::test]
async fn an_identifier_the_account_never_held_states_the_fixed_sentence() {
    let connect = Connect::new();
    let (live_id, _) = connect
        .create_instance(connect_managed("sentenceneighbour"))
        .await;

    let minted = "7f3c9b21-0d4e-4a86-9c15-2b6f8e5d1a30";
    let rows: Vec<(&str, String)> = vec![
        ("the UUID shape Connect mints", minted.to_string()),
        ("the same shape in upper case", minted.to_ascii_uppercase()),
        ("one character, the modelled minimum length", "a".to_string()),
        (
            "100 characters, the modelled maximum length",
            "i".repeat(100),
        ),
        ("a name, not an identifier", "support".to_string()),
        ("digits only", "9876543210".to_string()),
        (
            "a prefix of the live instance's identifier",
            live_id[..live_id.len() - 1].to_string(),
        ),
    ];

    for (case, instance_id) in rows {
        assert_ne!(
            instance_id, live_id,
            "case {case:?}: the row has to name an instance the store does not hold"
        );
        assert_each_operation_states_its_sentence(&connect, case, &instance_id, false).await;
    }

    // The instance that IS there is served by the plane, not refused.
    let read = connect
        .send_answer("GET", &format!("/instance/{live_id}"), None)
        .await;
    assert_eq!(
        read.body["Instance"]["Id"].as_str(),
        Some(live_id.as_str()),
        "the live instance still reads back, got {}",
        read.body
    );
}

/// RULE (both sentences in one store): the two operations of the SAME retired identifier
/// answer their two different sentences, and an identifier of the same minted form the
/// account never held answers the fixed one — so the sentence follows the operation asked and
/// the account's history of the identifier, not the form of the label.
///
/// The positive control runs first: on a LIVE instance the mutation is served and the toggle
/// reads back, so the refusals below belong to the identifier rather than to the operation.
#[tokio::test]
async fn the_two_sentences_are_told_apart_in_one_store() {
    let connect = Connect::new();
    let (instance_id, _) = connect
        .create_instance(connect_managed("sentenceroundtrip"))
        .await;

    let attribute_type = "CONTACTFLOW_LOGS";
    let set = connect
        .send_answer(
            "POST",
            &format!("/instance/{instance_id}/attribute/{attribute_type}"),
            Some(json!({ "Value": ENABLED })),
        )
        .await;
    assert_eq!(
        set.status, 200,
        "UpdateInstanceAttribute on a live instance: got {} {}",
        set.status, set.body
    );
    let stored = connect
        .send_answer(
            "GET",
            &format!("/instance/{instance_id}/attribute/{attribute_type}"),
            None,
        )
        .await;
    assert_eq!(
        stored.body["Attribute"]["Value"].as_str(),
        Some(ENABLED),
        "the toggle the mutation set reads back, got {}",
        stored.body
    );

    let deleted = connect
        .send_answer("DELETE", &format!("/instance/{instance_id}"), None)
        .await;
    assert_eq!(
        deleted.status, 200,
        "DeleteInstance of a live instance: got {} {}",
        deleted.status, deleted.body
    );

    // The same identifier, the two operations, the two sentences.
    let read = connect
        .send_answer("GET", &format!("/instance/{instance_id}"), None)
        .await;
    let expected = record_sentence(&instance_id);
    let actual = message_of(&read.body);
    assert_eq!(
        actual, expected,
        "case \"DescribeInstance of the retired identifier\": expected message {expected:?}, \
         got {actual:?}"
    );
    let mutated = connect
        .send_answer(
            "POST",
            &format!("/instance/{instance_id}/attribute/{attribute_type}"),
            Some(json!({ "Value": DISABLED })),
        )
        .await;
    let expected = attribute_mutation_sentence(&instance_id);
    let actual = message_of(&mutated.body);
    assert_eq!(
        mutated.status, 404,
        "case \"UpdateInstanceAttribute of the retired identifier\": expected HTTP 404, got \
         {} {}",
        mutated.status, mutated.body
    );
    assert_eq!(
        actual, expected,
        "case \"UpdateInstanceAttribute of the retired identifier\": expected message \
         {expected:?}, got {actual:?}"
    );
    assert_ne!(
        attribute_mutation_sentence(&instance_id),
        record_sentence(&instance_id),
        "the two sentences of this plane are distinct templates"
    );

    // An identifier of the same minted form this account was never given: the fixed sentence
    // on both operations, in the same store.
    let never_allocated = "11111111-2222-3333-4444-555555555555";
    assert_ne!(
        never_allocated, instance_id,
        "the never-allocated identifier must name no instance this account held"
    );
    assert_each_operation_states_its_sentence(
        &connect,
        "an identifier of the same form the account never held",
        never_allocated,
        false,
    )
    .await;
}
