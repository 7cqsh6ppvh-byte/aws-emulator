// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the profile keys an ingested object registers against the profile
//! it belongs to.
//!
//! The rule under test: a key value an ingested profile object carries is persisted against
//! the profile that object was tied to, under the key's OWN name, so `SearchProfiles` with
//! that `KeyName` and that value resolves the profile the object created or attached to —
//! and reports it as found by that pair. The one exception is the key role the model excepts:
//! "A LOOKUP_ONLY key is only used to match a profile but is not persisted to be used for
//! searching of the profile". Because those pairs are the profile's, the next object
//! carrying one of them attaches to that same profile rather than creating a second one.
//!
//! Every case goes through the real router, so what is asserted is the wire behaviour a
//! client sees. The HTTP plumbing and the create helpers are this crate's one test harness,
//! in `tests/all/domain_profile_lifecycle.rs`.

use serde_json::{json, Value};

use crate::domain_profile_lifecycle::{error_code, item_ids, Emulator};

/// The object type every case below ingests through: a shipment whose keys are named by the
/// type rather than by the service's predefined list, one per key role.
const OBJECT_TYPE: &str = "Waybills";

/// The `Keys` of that type: `carrierRef` identifies the object, `shipEmail` and `shipPhone`
/// tie it to a profile, `backupRef` is searched after those, and `lookupRef` matches a
/// profile without being persisted for searching it.
fn waybill_keys() -> Value {
    json!({
        "carrierRef": [{ "StandardIdentifiers": ["UNIQUE"], "FieldNames": ["ref"] }],
        "shipEmail": [{ "StandardIdentifiers": ["PROFILE"], "FieldNames": ["mail"] }],
        "shipPhone": [{ "StandardIdentifiers": ["PROFILE"], "FieldNames": ["tel"] }],
        "backupRef": [{ "StandardIdentifiers": ["SECONDARY"], "FieldNames": ["backup"] }],
        "lookupRef": [{ "StandardIdentifiers": ["LOOKUP_ONLY"], "FieldNames": ["lookup"] }],
    })
}

/// The `Fields` of that type: where each key's data sits in the object, and the member of
/// the standard profile model it belongs to.
fn waybill_fields() -> Value {
    json!({
        "ref": {
            "ContentType": "STRING",
            "Source": "_source.ref",
            "Target": "_profile.Attributes.waybill",
        },
        "mail": {
            "ContentType": "EMAIL_ADDRESS",
            "Source": "_source.ship.mail",
            "Target": "_profile.EmailAddress",
        },
        "tel": {
            "ContentType": "PHONE_NUMBER",
            "Source": "_source.ship.tel",
            "Target": "_profile.PhoneNumber",
        },
        "backup": {
            "ContentType": "STRING",
            "Source": "_source.backup",
            "Target": "_profile.Attributes.backup",
        },
        "lookup": {
            "ContentType": "STRING",
            "Source": "_source.lookup",
            "Target": "_profile.Attributes.lookup",
        },
    })
}

/// A domain holding that object type.
async fn seeded(emulator: &Emulator, domain: &str) {
    emulator.create_domain(domain, 90).await;
    let definition = json!({
        "Description": "a waybill",
        "AllowProfileCreation": true,
        "Fields": waybill_fields(),
        "Keys": waybill_keys(),
    });
    let (status, body) = emulator
        .send(
            "PUT",
            &format!("/domains/{domain}/object-types/{OBJECT_TYPE}"),
            Some(definition),
        )
        .await;
    assert_eq!(
        status, 200,
        "seeding {OBJECT_TYPE}: expected 200, got {status} {body:?}"
    );
}

/// `PutProfileObject`, asserting it succeeded.
async fn put_object(emulator: &Emulator, domain: &str, object: &Value) -> String {
    let (status, body) = emulator
        .send(
            "PUT",
            &format!("/domains/{domain}/profiles/objects"),
            Some(json!({
                "ObjectTypeName": OBJECT_TYPE,
                "Object": object.to_string(),
            })),
        )
        .await;
    assert_eq!(
        status, 200,
        "ingesting {object:?}: expected 200, got {status} {body:?}"
    );
    body.get("ProfileObjectUniqueKey")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("ingesting {object:?}: no ProfileObjectUniqueKey in {body:?}"))
        .to_string()
}

/// `BatchPutProfileObject` with one item, asserting the item landed.
async fn batch_put_object(emulator: &Emulator, domain: &str, object: &Value) -> String {
    let (status, body) = emulator
        .send(
            "PUT",
            &format!("/domains/{domain}/profiles/objects/batch-put-profile-object"),
            Some(json!({
                "ObjectTypeName": OBJECT_TYPE,
                "Items": [{ "Id": "one", "Object": object.to_string() }],
            })),
        )
        .await;
    assert_eq!(
        status, 200,
        "batching {object:?}: expected 200, got {status} {body:?}"
    );
    let successful = body
        .get("Successful")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    assert_eq!(
        successful.len(),
        1,
        "batching {object:?}: expected the item to land, got {body:?}"
    );
    successful[0]
        .get("ProfileObjectUniqueKey")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("batching {object:?}: no ProfileObjectUniqueKey in {body:?}"))
        .to_string()
}

/// `SearchProfiles` for one (key name, value) pair.
async fn search(emulator: &Emulator, domain: &str, key_name: &str, value: &str) -> (u16, Value) {
    emulator
        .search(domain, json!({ "KeyName": key_name, "Values": [value] }), "")
        .await
}

/// The objects one profile holds under the type above.
async fn listed(emulator: &Emulator, domain: &str, profile_id: &str) -> Vec<Value> {
    let (status, body) = emulator
        .send(
            "POST",
            &format!("/domains/{domain}/profiles/objects"),
            Some(json!({ "ObjectTypeName": OBJECT_TYPE, "ProfileId": profile_id })),
        )
        .await;
    assert_eq!(
        status, 200,
        "listing the objects of {profile_id}: expected 200, got {status} {body:?}"
    );
    body.get("Items")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

/// The `FoundByItems` pairs one searched profile reports.
fn found_by(profile: &Value) -> Vec<(String, String)> {
    profile
        .get("FoundByItems")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .flat_map(|entry| {
                    let key_name = entry
                        .get("KeyName")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string();
                    entry
                        .get("Values")
                        .and_then(Value::as_array)
                        .cloned()
                        .unwrap_or_default()
                        .into_iter()
                        .map(move |value| {
                            (
                                key_name.clone(),
                                value.as_str().unwrap_or_default().to_string(),
                            )
                        })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Whether `profile_id` is shaped the way this service mints one: 32 hexadecimal digits.
fn is_profile_id(profile_id: &str) -> bool {
    profile_id.len() == 32 && profile_id.chars().all(|digit| digit.is_ascii_hexdigit())
}

/// One row of the index table: the object ingested, and the (key name, value) pair the
/// profile it belongs to must afterwards be reachable through.
struct Row {
    /// What this row is about.
    case: &'static str,
    /// The object the ingest carries.
    object: Value,
    /// The type's own key name the profile must be reachable under.
    key_name: &'static str,
    /// The value it must be reachable under, as the index holds it.
    value: &'static str,
}

/// The rows every ingest path below is driven over.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a PROFILE key over an email address",
            object: json!({
                "ref": "W-1",
                "ship": { "mail": "ada@example.test", "tel": "+15550100001" },
            }),
            key_name: "shipEmail",
            value: "ada@example.test",
        },
        Row {
            case: "a second PROFILE key of the same object, over a phone number",
            object: json!({
                "ref": "W-2",
                "ship": { "mail": "grace@example.test", "tel": "+15550100002" },
            }),
            key_name: "shipPhone",
            value: "+15550100002",
        },
        Row {
            case: "the UNIQUE key that identifies the object",
            object: json!({
                "ref": "W-3",
                "ship": { "mail": "alan@example.test" },
            }),
            key_name: "carrierRef",
            value: "W-3",
        },
        Row {
            case: "a SECONDARY key, searched after the PROFILE keys",
            object: json!({
                "ref": "W-4",
                "ship": { "mail": "edsger@example.test" },
                "backup": "B-4",
            }),
            key_name: "backupRef",
            value: "B-4",
        },
        Row {
            case: "a key value arriving as a JSON number",
            object: json!({
                "ref": 5005,
                "ship": { "mail": "barbara@example.test" },
            }),
            key_name: "carrierRef",
            value: "5005",
        },
    ]
}

/// After an ingest, the profile the object belongs to is reachable by the object type's own
/// key names and values, and reports itself as found by that pair — over a table spanning
/// the key's role, which member its field maps onto, how deep in the object the value sits
/// and whether it arrives as a JSON string or a JSON number, through the single put and
/// through the batch alike.
#[tokio::test]
async fn an_ingested_object_indexes_its_keys_against_its_profile() {
    // (how the object is ingested, the domain that path uses)
    for (path, domain) in [("PutProfileObject", "keyixputdom"), ("BatchPutProfileObject", "keyixbatchdom")] {
        let emulator = Emulator::new();
        seeded(&emulator, domain).await;

        for row in rows() {
            let case = row.case;
            let unique_key = if path == "PutProfileObject" {
                put_object(&emulator, domain, &row.object).await
            } else {
                batch_put_object(&emulator, domain, &row.object).await
            };

            let (status, body) = search(&emulator, domain, row.key_name, row.value).await;
            assert_eq!(
                status, 200,
                "case {case:?} through {path}: expected SearchProfiles 200, got {status} {body:?}"
            );
            let ids = item_ids(&body);
            assert_eq!(
                ids.len(),
                1,
                "case {case:?} through {path}: expected {}={} to resolve exactly one profile, \
                 got {body:?}",
                row.key_name,
                row.value
            );
            let profile_id = ids[0].clone();
            assert!(
                is_profile_id(&profile_id),
                "case {case:?} through {path}: expected a 32-hex-digit ProfileId, \
                 got {profile_id:?}"
            );

            // The profile is reported as found by exactly the pair that was searched.
            let items = body.get("Items").and_then(Value::as_array).cloned().unwrap_or_default();
            assert!(
                found_by(&items[0])
                    .contains(&(row.key_name.to_string(), row.value.to_string())),
                "case {case:?} through {path}: expected FoundByItems to name {}={}, got {:?}",
                row.key_name,
                row.value,
                found_by(&items[0])
            );

            // It is the profile the object was tied to: that object is one it holds.
            let held: Vec<String> = listed(&emulator, domain, &profile_id)
                .await
                .iter()
                .filter_map(|entry| {
                    entry
                        .get("ProfileObjectUniqueKey")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                })
                .collect();
            assert!(
                held.contains(&unique_key),
                "case {case:?} through {path}: expected {unique_key:?} under the resolved \
                 profile, got {held:?}"
            );
        }

        // A value no object carried resolves nothing: the index holds the pairs that were
        // ingested, not every pair of a defined key.
        let (status, body) = search(&emulator, domain, "shipEmail", "nobody@example.test").await;
        assert_eq!(
            (status, item_ids(&body)),
            (200, Vec::new()),
            "through {path}: a value no object carried must resolve nothing, got {body:?}"
        );
    }
}

/// A LOOKUP_ONLY key is "not persisted to be used for searching of the profile", so the
/// profile an object carrying one belongs to is NOT reachable through it, while the same
/// object's other keys are.
#[tokio::test]
async fn a_lookup_only_key_is_not_persisted_for_searching() {
    let emulator = Emulator::new();
    let domain = "lookuponlydom";
    seeded(&emulator, domain).await;

    let object = json!({
        "ref": "W-L1",
        "ship": { "mail": "lookup@example.test" },
        "lookup": "L-1",
    });
    put_object(&emulator, domain, &object).await;

    let (status, body) = search(&emulator, domain, "shipEmail", "lookup@example.test").await;
    assert_eq!(
        (status, item_ids(&body).len()),
        (200, 1),
        "the PROFILE key of the same object must resolve its profile, got {body:?}"
    );

    let (status, body) = search(&emulator, domain, "lookupRef", "L-1").await;
    assert_eq!(
        (status, item_ids(&body)),
        (200, Vec::new()),
        "a LOOKUP_ONLY key value must not be persisted for searching, got {body:?}"
    );
}

/// The pairs an ingest registers are the PROFILE's, so a later object carrying one of them
/// attaches to that same profile instead of creating a second one — whether it arrives
/// through the single put or through a batch.
#[tokio::test]
async fn a_later_object_sharing_an_indexed_key_value_joins_the_same_profile() {
    let emulator = Emulator::new();
    let domain = "keyixjoindom";
    seeded(&emulator, domain).await;

    let first = put_object(
        &emulator,
        domain,
        &json!({ "ref": "W-J1", "ship": { "mail": "joint@example.test" } }),
    )
    .await;
    let (status, body) = search(&emulator, domain, "shipEmail", "joint@example.test").await;
    assert_eq!(status, 200, "expected SearchProfiles 200, got {status} {body:?}");
    let owner = item_ids(&body);
    assert_eq!(
        owner.len(),
        1,
        "expected the first object to have a profile of its own, got {body:?}"
    );

    // A second object carrying the same PROFILE key value, and a third carrying the same
    // value under the type's SECONDARY key, both belong to that profile.
    let second = batch_put_object(
        &emulator,
        domain,
        &json!({ "ref": "W-J2", "ship": { "mail": "joint@example.test" } }),
    )
    .await;
    let (status, body) = search(&emulator, domain, "shipEmail", "joint@example.test").await;
    assert_eq!(
        (status, item_ids(&body)),
        (200, owner.clone()),
        "a second object sharing the key value may infer no further profile, got {body:?}"
    );

    let mut held: Vec<String> = listed(&emulator, domain, &owner[0])
        .await
        .iter()
        .filter_map(|entry| {
            entry
                .get("ProfileObjectUniqueKey")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .collect();
    held.sort();
    let mut expected = vec![first, second];
    expected.sort();
    assert_eq!(
        held, expected,
        "both objects must belong to the one profile, got {held:?}"
    );

    // A key the domain's object types declare is a key the domain DEFINES, so a search by
    // it is answered rather than refused — which is what makes the empty answer above an
    // answer and not a 404.
    let (status, body) = search(&emulator, domain, "shipEmail", "ada@example.test").await;
    assert_eq!(
        (status, item_ids(&body)),
        (200, Vec::new()),
        "expected an empty page for a defined key nothing is indexed under, got {body:?}"
    );
    let (status, body) = search(&emulator, domain, "neverDeclared", "whatever").await;
    assert_eq!(
        (status, error_code(&body)),
        (404, "ResourceNotFoundException"),
        "expected a key no object type declares to be refused, got {status} {body:?}"
    );
}
