// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the SENTENCE each refusal of the profile-object surface carries.
//!
//! The rule under test: every refusal this surface answers with carries the sentence that
//! error class is worded with, whose fixed text is exact and whose only variable parts are
//! the ones taken from the request:
//!
//! 1. An `Object` that is not a string serialized from a JSON object is `BadRequestException`
//!    (400) with one fixed sentence naming the ingest and the member that made the input
//!    invalid, interpolating NOTHING — `PutProfileObjectRequest$Object` is `@sensitive`
//!    (`smithy_query(query="operation", operation="PutProfileObject")`), so the offending
//!    text is never echoed back. `BatchPutProfileObject` reports the same class per ITEM,
//!    under that item's `Id` with `Code` 400, beside the items that landed.
//! 2. A profile object the named object type and profile do not hold is
//!    `ResourceNotFoundException` (404) with one fixed sentence naming the resource kind
//!    generically, interpolating nothing — in particular not the `ProfileObjectUniqueKey`
//!    the request carried.
//! 3. An object type the domain has not defined is `ResourceNotFoundException` (404) worded
//!    the way the SURFACE that reports it words it, with the `ObjectTypeName` the request
//!    carried as its only variable part: the profile-object listing says the resource kind
//!    "is not found", while the object-type resource surface and the ingest operations each
//!    keep their own sentence for the same absence.
//!
//! Every case goes through the real router, so what is asserted is the wire behaviour a
//! client sees. The HTTP plumbing and the create helpers are this crate's one test harness,
//! in `tests/all/domain_profile_lifecycle.rs`; the object type these tests ingest through is
//! the contact record of `tests/all/profile_objects.rs`.

use serde_json::{json, Value};

use crate::domain_profile_lifecycle::{error_code, error_message, Emulator};
use crate::profile_objects::{contact, ingest, put_contact_type};

/// The sentence an `Object` that is not serialized from a JSON object is refused with:
/// fixed text, trailing period included, interpolating nothing of the request.
const OBJECT_INVALID: &str = "Failed to put profile object due to the Object is invalid.";

/// The sentence a profile object the store does not hold is refused with: fixed text,
/// interpolating nothing of the request.
const PROFILE_OBJECT_NOT_FOUND: &str = "Profile object is not found in the system";

/// The object type every test below ingests through.
const OBJECT_TYPE: &str = "Contact_Record";

/// `PutProfileObject` over the wire, with the `Object` text exactly as given:
/// `PUT /domains/{DomainName}/profiles/objects`.
async fn put_raw(emulator: &Emulator, domain: &str, object: &str) -> (u16, Value) {
    emulator
        .send(
            "PUT",
            &format!("/domains/{domain}/profiles/objects"),
            Some(json!({ "ObjectTypeName": OBJECT_TYPE, "Object": object })),
        )
        .await
}

/// `BatchPutProfileObject` over the wire:
/// `PUT /domains/{DomainName}/profiles/objects/batch-put-profile-object`.
async fn batch_put(emulator: &Emulator, domain: &str, items: Vec<Value>) -> (u16, Value) {
    emulator
        .send(
            "PUT",
            &format!("/domains/{domain}/profiles/objects/batch-put-profile-object"),
            Some(json!({ "ObjectTypeName": OBJECT_TYPE, "Items": items })),
        )
        .await
}

/// `ListProfileObjects` over the wire: `POST /domains/{DomainName}/profiles/objects`.
async fn list_objects(
    emulator: &Emulator,
    domain: &str,
    object_type: &str,
    profile_id: &str,
) -> (u16, Value) {
    emulator
        .send(
            "POST",
            &format!("/domains/{domain}/profiles/objects"),
            Some(json!({ "ObjectTypeName": object_type, "ProfileId": profile_id })),
        )
        .await
}

/// `DeleteProfileObject` over the wire:
/// `POST /domains/{DomainName}/profiles/objects/delete`.
async fn delete_object(
    emulator: &Emulator,
    domain: &str,
    object_type: &str,
    profile_id: &str,
    unique_key: &str,
) -> (u16, Value) {
    emulator
        .send(
            "POST",
            &format!("/domains/{domain}/profiles/objects/delete"),
            Some(json!({
                "ObjectTypeName": object_type,
                "ProfileId": profile_id,
                "ProfileObjectUniqueKey": unique_key,
            })),
        )
        .await
}

/// One list of a batch response, as the (`Id`, `Code`, `Message`) triples it carries.
fn failed(body: &Value) -> Vec<(String, i64, String)> {
    body.get("Failed")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|entry| {
            (
                member(entry, "Id"),
                entry.get("Code").and_then(Value::as_i64).unwrap_or_default(),
                member(entry, "Message"),
            )
        })
        .collect()
}

/// The `Id`s a batch response reports under `Successful`, in report order.
fn successful_ids(body: &Value) -> Vec<String> {
    body.get("Successful")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|entry| member(entry, "Id"))
        .collect()
}

/// One string member of a response entry, empty when it carries none.
fn member(entry: &Value, name: &str) -> String {
    entry
        .get(name)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// A domain holding the contact-record type and one profile, ready to ingest into.
async fn seeded(domain: &str) -> (Emulator, String) {
    let emulator = Emulator::new();
    emulator.create_domain(domain, 90).await;
    put_contact_type(&emulator, domain, OBJECT_TYPE, true).await;
    let profile_id = emulator
        .create_profile(domain, json!({ "PhoneNumber": "+15557770001" }))
        .await;
    (emulator, profile_id)
}

/// An `Object` that is not serialized from a JSON object earns the one fixed sentence for
/// that class, from the single ingest and from a batch item alike — over a table spanning
/// the FORMS such a value takes. Each row carries a marker the message must not echo, since
/// the member is sensitive.
#[tokio::test]
async fn an_object_that_is_not_serialized_json_is_refused_in_one_fixed_sentence() {
    let (emulator, _) = seeded("msgdom").await;

    // (case, the `Object` text the request carries, a marker only that text contains).
    // `Object` is `stringifiedJson`, len 1..256000 and sensitive
    // (`smithy_query(query="operation", operation="PutProfileObject")`), so every row sits
    // inside the bounds and varies only the FORM of what was serialized.
    let rows: Vec<(&str, String, &str)> = vec![
        ("text that is not JSON at all", "marker-1 is prose".to_string(), "marker-1"),
        ("a truncated JSON object", r#"{"contactId":"marker-2","#.to_string(), "marker-2"),
        (
            "a JSON object followed by trailing text",
            r#"{"contactId":"marker-3"} and more"#.to_string(),
            "marker-3",
        ),
        ("single-quoted pseudo-JSON", r#"{'contactId':'marker-4'}"#.to_string(), "marker-4"),
        (
            "a member whose value is not a JSON literal",
            r#"{"contactId":"marker-5","seen":NaN}"#.to_string(),
            "marker-5",
        ),
        ("a bare word", "marker-6".to_string(), "marker-6"),
    ];

    for (case, object, marker) in rows {
        let (status, body) = put_raw(&emulator, "msgdom", &object).await;
        assert_eq!(
            (status, error_code(&body), error_message(&body)),
            (400, "BadRequestException", OBJECT_INVALID),
            "case {case:?}: expected 400 BadRequestException {OBJECT_INVALID:?}, \
             got {status} {body:?}"
        );
        assert!(
            !error_message(&body).contains(marker),
            "case {case:?}: the sensitive Object must not be echoed, got {body:?}"
        );

        // The batch reports the very same class per ITEM, under that item's own `Id` with
        // the status that class carries, and the item beside it still lands.
        let control = contact(
            &format!("control-{marker}"),
            json!({ "phone": "+15557770001" }),
            json!({}),
        )
        .to_string();
        let (status, body) = batch_put(
            &emulator,
            "msgdom",
            vec![
                json!({ "Id": "under-test", "Object": object }),
                json!({ "Id": "control", "Object": control }),
            ],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: an item-level refusal is reported IN a successful response, \
             got {status} {body:?}"
        );
        assert_eq!(
            failed(&body),
            vec![(
                "under-test".to_string(),
                400,
                OBJECT_INVALID.to_string()
            )],
            "case {case:?}: expected the item refused with {OBJECT_INVALID:?}, got {body:?}"
        );
        assert_eq!(
            successful_ids(&body),
            vec!["control".to_string()],
            "case {case:?}: the item beside the refused one must still land, got {body:?}"
        );
    }
}

/// A profile object the named object type and profile do not hold earns one fixed sentence,
/// whatever the `ProfileObjectUniqueKey` the request carried — over a table spanning which
/// part of the triple is absent and the forms the key takes.
#[tokio::test]
async fn an_absent_profile_object_is_refused_in_one_fixed_sentence() {
    let (emulator, profile_id) = seeded("delmsgdom").await;
    let held = ingest(
        &emulator,
        "delmsgdom",
        OBJECT_TYPE,
        &contact("c-1", json!({ "phone": "+15557770001" }), json!({})),
    )
    .await;

    // `ProfileObjectUniqueKey` is `string1To255`, len 1..255
    // (`smithy_query(query="operation", operation="DeleteProfileObject")`): the rows span
    // both published bounds, a key of the form the service derives, and the triple's other
    // two members naming something the store does not hold.
    let rows: Vec<(&str, &str, &str, String)> = vec![
        ("a key the profile never held", OBJECT_TYPE, profile_id.as_str(), "f".repeat(64)),
        ("a key at the minimum length", OBJECT_TYPE, profile_id.as_str(), "k".to_string()),
        ("a key at the maximum length", OBJECT_TYPE, profile_id.as_str(), "9".repeat(255)),
        (
            "an object type the domain does not hold",
            "Never_Defined",
            profile_id.as_str(),
            held.clone(),
        ),
        (
            "a profile the object is not tied to",
            OBJECT_TYPE,
            "00000000000000000000000000000000",
            held.clone(),
        ),
    ];

    for (case, object_type, profile, unique_key) in rows {
        let (status, body) = delete_object(&emulator, "delmsgdom", object_type, profile, &unique_key)
            .await;
        assert_eq!(
            (status, error_code(&body), error_message(&body)),
            (404, "ResourceNotFoundException", PROFILE_OBJECT_NOT_FOUND),
            "case {case:?}: expected 404 ResourceNotFoundException \
             {PROFILE_OBJECT_NOT_FOUND:?}, got {status} {body:?}"
        );
        assert!(
            !error_message(&body).contains(unique_key.as_str()),
            "case {case:?}: the submitted key must not be echoed, got {body:?}"
        );
    }

    // The object that IS held is deleted once and refused in the same sentence afterwards,
    // so the sentence is the store's answer rather than a property of the key's form.
    let (status, body) = delete_object(&emulator, "delmsgdom", OBJECT_TYPE, &profile_id, &held).await;
    assert_eq!(
        status, 200,
        "case \"a held object\": expected 200, got {status} {body:?}"
    );
    let (status, body) = delete_object(&emulator, "delmsgdom", OBJECT_TYPE, &profile_id, &held).await;
    assert_eq!(
        (status, error_code(&body), error_message(&body)),
        (404, "ResourceNotFoundException", PROFILE_OBJECT_NOT_FOUND),
        "case \"the same object again\": expected 404 ResourceNotFoundException \
         {PROFILE_OBJECT_NOT_FOUND:?}, got {status} {body:?}"
    );
    assert!(
        !error_message(&body).contains(held.as_str()),
        "case \"the same object again\": the submitted key must not be echoed, got {body:?}"
    );
}

/// An object type the domain has not defined is reported by the profile-object listing in
/// its own sentence, with the name the request carried as its only variable part — over a
/// table spanning the forms `ObjectTypeName` allows.
#[tokio::test]
async fn an_undefined_object_type_is_reported_by_the_listing_in_its_own_sentence() {
    let (emulator, profile_id) = seeded("listmsgdom").await;

    // `ObjectTypeName` is `typeName`, len 1..255, pattern `^[a-zA-Z_][a-zA-Z_0-9-]*$`
    // (`smithy_query(query="operation", operation="ListProfileObjects")`): the rows span
    // both published bounds and each form the pattern allows.
    let names: Vec<(&str, String)> = vec![
        ("a name of words", "Never_Defined".to_string()),
        ("a name at the minimum length", "A".to_string()),
        ("a name starting with an underscore", "_Unregistered_Type".to_string()),
        ("a name carrying digits and hyphens", "Mixed-Case-9".to_string()),
        ("a name at the maximum length", format!("T{}", "x".repeat(254))),
    ];

    for (case, name) in &names {
        let expected = format!("ObjectType {name} is not found");
        let (status, body) = list_objects(&emulator, "listmsgdom", name, &profile_id).await;
        assert_eq!(
            (status, error_code(&body), error_message(&body)),
            (404, "ResourceNotFoundException", expected.as_str()),
            "case {case:?}: expected 404 ResourceNotFoundException {expected:?}, \
             got {status} {body:?}"
        );
    }

    // A type the domain DOES hold is served, so the sentence above is about the absence and
    // not about the listing refusing every name.
    let (status, body) = list_objects(&emulator, "listmsgdom", OBJECT_TYPE, &profile_id).await;
    assert_eq!(
        (status, body.get("Items")),
        (200, Some(&json!([]))),
        "case \"a type the domain holds\": expected an empty page, got {status} {body:?}"
    );

    // The same absence reported from another surface keeps THAT surface's sentence: the
    // ingest operations name the input member and the domain the type was looked for in.
    let (status, body) = put_raw(
        &emulator,
        "listmsgdom",
        &contact("c-2", json!({ "phone": "+15557770002" }), json!({})).to_string(),
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"a type the domain holds\": expected the ingest to be served, \
         got {status} {body:?}"
    );
    for (case, name) in &names {
        let expected = format!("The ObjectTypeName {name} is not found in the domain");
        let (status, body) = emulator
            .send(
                "PUT",
                "/domains/listmsgdom/profiles/objects",
                Some(json!({ "ObjectTypeName": name, "Object": "{\"contactId\":\"c-3\"}" })),
            )
            .await;
        assert_eq!(
            (status, error_code(&body), error_message(&body)),
            (404, "ResourceNotFoundException", expected.as_str()),
            "case {case:?}: the ingest keeps its own sentence, got {status} {body:?}"
        );
    }
}
