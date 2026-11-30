// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the key values an ingested profile object must carry, and for the
//! two whole-request refusals of a batch of them.
//!
//! The rules under test:
//!
//! 1. An object type's `Keys` say what an object of that type carries: "Each ProfileObject
//!    can have only 1 UNIQUE key but multiple PROFILE keys", a `PROFILE` key "can be used
//!    to tie an object to a PROFILE" and a `SECONDARY` key "will be used to search for
//!    profiles after all other PROFILE keys have been searched". So an object carrying no
//!    value for a key role its type declares — nothing for its `UNIQUE` key, or nothing for
//!    any of its profile-matching keys — is not an object of that type: the ingest is
//!    refused with HTTP 400 and the service's fixed sentence for it, and nothing is
//!    persisted. `PutProfileObject` reports that as `BadRequestException`;
//!    `BatchPutProfileObject` reports it per item, under the item's own `Id`, beside the
//!    items that landed.
//! 2. `BatchPutProfileObjectRequestItem$Id` is "a unique identifier for this item in the
//!    batch request. Used to correlate items in the response", so `Items` repeating one
//!    `Id` leave the response ambiguous: the whole request is refused with
//!    `BadRequestException` (400) naming the repeated id, and no item is written.
//! 3. An `ObjectTypeName` the domain has not defined is reported by the ingest operations
//!    in their own sentence, naming the input member and the domain it was looked for in.
//!
//! Every case goes through the real router, so what is asserted is the wire behaviour a
//! client sees. The HTTP plumbing and the create helpers are this crate's one test harness,
//! in `tests/all/domain_profile_lifecycle.rs`.

use serde_json::{json, Value};

use service_com_amazonaws_customerprofiles_customerprofiles_20200815::state::service_state;

use crate::domain_profile_lifecycle::{error_code, error_message, Emulator, REGION};

/// The sentence the service refuses an object carrying none of a declared key role's values
/// with: fixed text naming the two roles, interpolating nothing of the request.
const KEY_DOES_NOT_EXIST: &str = "The UNIQUE key or PROFILE key does not exist in the profile object";

/// The `Fields` every type below maps its objects through: one field per member the keys
/// name, each saying where the data sits (`Source`) and which member of the standard
/// profile model it belongs to (`Target`).
fn fields() -> Value {
    json!({
        "visit": {
            "ContentType": "STRING",
            "Source": "_source.visit",
            "Target": "_profile.Attributes.visit",
        },
        "member": {
            "ContentType": "STRING",
            "Source": "_source.customer.member",
            "Target": "_profile.AccountNumber",
        },
        "mail": {
            "ContentType": "EMAIL_ADDRESS",
            "Source": "_source.customer.mail",
            "Target": "_profile.EmailAddress",
        },
    })
}

/// `PutProfileObjectType` over the wire, asserting it succeeded.
async fn put_type(emulator: &Emulator, domain: &str, name: &str, keys: Value) {
    let definition = json!({
        "Description": "a type whose keys say what its objects carry",
        "AllowProfileCreation": true,
        "Fields": fields(),
        "Keys": keys,
    });
    let (status, body) = emulator
        .send(
            "PUT",
            &format!("/domains/{domain}/object-types/{name}"),
            Some(definition.clone()),
        )
        .await;
    assert_eq!(
        status, 200,
        "seeding {name:?} with {definition:?}: expected 200, got {status} {body:?}"
    );
}

/// `PutProfileObject` over the wire, with the `Object` text exactly as given.
async fn put_raw(emulator: &Emulator, domain: &str, object_type: &str, object: &str) -> (u16, Value) {
    emulator
        .send(
            "PUT",
            &format!("/domains/{domain}/profiles/objects"),
            Some(json!({ "ObjectTypeName": object_type, "Object": object })),
        )
        .await
}

/// `BatchPutProfileObject` over the wire.
async fn batch_put(
    emulator: &Emulator,
    domain: &str,
    object_type: &str,
    items: Vec<Value>,
) -> (u16, Value) {
    emulator
        .send(
            "PUT",
            &format!("/domains/{domain}/profiles/objects/batch-put-profile-object"),
            Some(json!({ "ObjectTypeName": object_type, "Items": items })),
        )
        .await
}

/// One batch item: the `Id` that correlates it with its answer and the `Object` text.
fn item(id: &str, object: &str) -> Value {
    json!({ "Id": id, "Object": object })
}

/// The (`Id`, `Code`, `Message`) triples of a response's `Failed`, in report order.
fn failed(body: &Value) -> Vec<(String, i64, String)> {
    entries(body, "Failed")
        .into_iter()
        .map(|entry| {
            (
                text(&entry, "Id"),
                entry.get("Code").and_then(Value::as_i64).unwrap_or_default(),
                text(&entry, "Message"),
            )
        })
        .collect()
}

/// The `Id`s of a response's `Successful`, in report order.
fn successful_ids(body: &Value) -> Vec<String> {
    entries(body, "Successful")
        .iter()
        .map(|entry| text(entry, "Id"))
        .collect()
}

/// One list of a batch response, empty when it carries none.
fn entries(body: &Value, list: &str) -> Vec<Value> {
    body.get(list)
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

/// One string member of a response entry, empty when it carries none.
fn text(entry: &Value, member: &str) -> String {
    entry
        .get(member)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// How many profile objects the domain holds, read through the store the router shares: the
/// count a refused ingest must not move, whichever profile an accepted one tied its object
/// to.
fn objects_held(emulator: &Emulator, domain: &str) -> usize {
    let state = service_state(&*emulator.engine).expect("the store");
    let store = state.lock();
    store
        .domain(REGION, domain)
        .expect("the domain")
        .profile_objects
        .len()
}

/// One row of the key table: the keys a type declares, the object text, and whether an
/// object of that shape is one of that type's objects.
struct Row {
    /// What this row is about.
    case: &'static str,
    /// The `Keys` the object type declares.
    keys: Value,
    /// The `Object` text the ingest carries.
    object: String,
    /// Whether the ingest must be served.
    served: bool,
}

/// An object carrying no value for a key role its type declares is refused, by the single
/// put and per item by the batch alike; one that carries every declared role lands.
///
/// The table spans which roles the type declares (`UNIQUE` and `PROFILE`, each alone, both,
/// a `SECONDARY` key as the profile-matching one, a key over two field names), which of
/// them the object carries, how deep in the object the value sits, whether the value
/// arrives as a JSON string or a JSON number, and the JSON kinds that carry no member at
/// all.
#[tokio::test]
async fn an_object_missing_a_declared_key_role_is_refused() {
    let unique_and_profile = json!({
        "visitKey": [{ "StandardIdentifiers": ["UNIQUE"], "FieldNames": ["visit"] }],
        "memberKey": [{ "StandardIdentifiers": ["PROFILE"], "FieldNames": ["member"] }],
    });
    let unique_only =
        json!({ "visitKey": [{ "StandardIdentifiers": ["UNIQUE"], "FieldNames": ["visit"] }] });
    let profile_only =
        json!({ "memberKey": [{ "StandardIdentifiers": ["PROFILE"], "FieldNames": ["member"] }] });
    let unique_and_secondary = json!({
        "visitKey": [{ "StandardIdentifiers": ["UNIQUE"], "FieldNames": ["visit"] }],
        "mailKey": [{ "StandardIdentifiers": ["SECONDARY"], "FieldNames": ["mail"] }],
    });
    let profile_over_two_fields = json!({
        "pairKey": [{ "StandardIdentifiers": ["PROFILE"], "FieldNames": ["member", "mail"] }],
    });

    let rows: Vec<Row> = vec![
        Row {
            case: "both declared roles carried",
            keys: unique_and_profile.clone(),
            object: json!({ "visit": "v-1", "customer": { "member": "M-1" } }).to_string(),
            served: true,
        },
        Row {
            case: "the profile key carried, the unique key missing",
            keys: unique_and_profile.clone(),
            object: json!({ "customer": { "member": "M-2" } }).to_string(),
            served: false,
        },
        Row {
            case: "the unique key carried, the profile key missing",
            keys: unique_and_profile.clone(),
            object: json!({ "visit": "v-3" }).to_string(),
            served: false,
        },
        Row {
            case: "neither declared role carried",
            keys: unique_and_profile.clone(),
            object: json!({ "unmapped": "nothing the keys name" }).to_string(),
            served: false,
        },
        Row {
            case: "a unique-key value arriving as a JSON number",
            keys: unique_and_profile.clone(),
            object: json!({ "visit": 4242, "customer": { "member": "M-5" } }).to_string(),
            served: true,
        },
        Row {
            case: "a type declaring only a unique key, carried",
            keys: unique_only.clone(),
            object: json!({ "visit": "v-6" }).to_string(),
            served: true,
        },
        Row {
            case: "a type declaring only a unique key, not carried",
            keys: unique_only.clone(),
            object: json!({ "customer": { "member": "M-7" } }).to_string(),
            served: false,
        },
        Row {
            case: "a type declaring only a profile key, carried",
            keys: profile_only.clone(),
            object: json!({ "customer": { "member": "M-8" } }).to_string(),
            served: true,
        },
        Row {
            case: "a type declaring only a profile key, not carried",
            keys: profile_only.clone(),
            object: json!({ "visit": "v-9" }).to_string(),
            served: false,
        },
        Row {
            case: "a secondary key as the profile-matching one, carried",
            keys: unique_and_secondary.clone(),
            object: json!({ "visit": "v-10", "customer": { "mail": "ada@example.test" } })
                .to_string(),
            served: true,
        },
        Row {
            case: "a secondary key as the profile-matching one, not carried",
            keys: unique_and_secondary.clone(),
            object: json!({ "visit": "v-11" }).to_string(),
            served: false,
        },
        Row {
            case: "a key over two field names, one of them carried",
            keys: profile_over_two_fields.clone(),
            object: json!({ "customer": { "mail": "grace@example.test" } }).to_string(),
            served: true,
        },
        Row {
            case: "a key over two field names, neither carried",
            keys: profile_over_two_fields.clone(),
            object: json!({ "visit": "v-13" }).to_string(),
            served: false,
        },
        Row {
            case: "a JSON array, which carries no member any field names",
            keys: unique_and_profile.clone(),
            object: json!([{ "visit": "v-14", "customer": { "member": "M-14" } }]).to_string(),
            served: false,
        },
        Row {
            case: "a JSON string, which carries no member any field names",
            keys: unique_and_profile.clone(),
            object: "\"v-15\"".to_string(),
            served: false,
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let emulator = Emulator::new();
        let domain = format!("keyruledom{index}");
        emulator.create_domain(&domain, 90).await;
        put_type(&emulator, &domain, "Visits", row.keys.clone()).await;

        // The single put: served, or refused as a bad request with the service's sentence.
        let (status, body) = put_raw(&emulator, &domain, "Visits", &row.object).await;
        let case = row.case;
        if row.served {
            assert_eq!(
                status, 200,
                "case {case:?}: an object carrying every declared key role lands, \
                 got {status} {body:?}"
            );
            assert!(
                body.get("ProfileObjectUniqueKey")
                    .and_then(Value::as_str)
                    .is_some_and(|key| !key.is_empty()),
                "case {case:?}: expected the derived key, got {body:?}"
            );
        } else {
            assert_eq!(
                (status, error_code(&body), error_message(&body)),
                (400, "BadRequestException", KEY_DOES_NOT_EXIST),
                "case {case:?}: expected 400 BadRequestException {KEY_DOES_NOT_EXIST:?}, \
                 got {status} {body:?}"
            );
            assert_eq!(
                objects_held(&emulator, &domain),
                0,
                "case {case:?}: a refused ingest persists nothing"
            );
        }

        // The batch reports the very same refusal per ITEM, under that item's own `Id`,
        // and the item beside it still lands.
        let control = json!({ "visit": "control", "customer": { "member": "CONTROL", "mail": "control@example.test" } })
            .to_string();
        let (status, body) = batch_put(
            &emulator,
            &domain,
            "Visits",
            vec![
                item("under-test", &row.object),
                item("control", &control),
            ],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: an item-level refusal is reported IN a successful response, \
             got {status} {body:?}"
        );
        let expected_failed: Vec<(String, i64, String)> = if row.served {
            Vec::new()
        } else {
            vec![(
                "under-test".to_string(),
                400,
                KEY_DOES_NOT_EXIST.to_string(),
            )]
        };
        assert_eq!(
            failed(&body),
            expected_failed,
            "case {case:?}: expected {expected_failed:?} under Failed, got {body:?}"
        );
        let expected_successful: Vec<String> = if row.served {
            vec!["under-test".to_string(), "control".to_string()]
        } else {
            vec!["control".to_string()]
        };
        assert_eq!(
            successful_ids(&body),
            expected_successful,
            "case {case:?}: expected {expected_successful:?} under Successful, got {body:?}"
        );
    }
}

/// `Items` repeating one `Id` refuse the whole request, naming the repeated id, and write
/// nothing — while the same items under distinct ids are served.
///
/// The table spans where the repeat sits, how many items share the id, how many ids are
/// repeated, and the form of the id itself.
#[tokio::test]
async fn a_batch_repeating_one_item_id_is_refused_whole() {
    let keys = json!({
        "visitKey": [{ "StandardIdentifiers": ["UNIQUE"], "FieldNames": ["visit"] }],
        "memberKey": [{ "StandardIdentifiers": ["PROFILE"], "FieldNames": ["member"] }],
    });
    let object = |visit: &str| {
        json!({ "visit": visit, "customer": { "member": "M-DUP" } }).to_string()
    };

    // (case, the ids the batch carries, the id the refusal must name)
    let rows: Vec<(&str, Vec<&str>, &str)> = vec![
        ("two adjacent items sharing one id", vec!["visit-a", "visit-a"], "visit-a"),
        (
            "two items sharing one id with another between them",
            vec!["visit-a", "visit-b", "visit-a"],
            "visit-a",
        ),
        (
            "three items sharing one id",
            vec!["visit-c", "visit-c", "visit-c"],
            "visit-c",
        ),
        (
            "two ids repeated, the first repeat named",
            vec!["visit-d", "visit-e", "visit-e", "visit-d"],
            "visit-e",
        ),
        (
            "an id of the minimum modelled length",
            vec!["i", "i"],
            "i",
        ),
        (
            "an id carrying the dash and underscore the pattern allows",
            vec!["visit_f-01", "visit_f-01"],
            "visit_f-01",
        ),
    ];

    let emulator = Emulator::new();
    let domain = "dupiddom";
    emulator.create_domain(domain, 90).await;
    put_type(&emulator, domain, "Visits", keys).await;

    for (case, ids, named) in rows {
        let items: Vec<Value> = ids
            .iter()
            .enumerate()
            .map(|(index, id)| item(id, &object(&format!("{id}-{index}"))))
            .collect();
        let (status, body) = batch_put(&emulator, domain, "Visits", items).await;
        let expected = format!("Id {named} is duplicated in request");
        assert_eq!(
            (status, error_code(&body), error_message(&body)),
            (400, "BadRequestException", expected.as_str()),
            "case {case:?}: expected 400 BadRequestException {expected:?}, got {status} {body:?}"
        );
        assert_eq!(
            objects_held(&emulator, domain),
            0,
            "case {case:?}: a refused batch writes nothing"
        );
    }

    // The same items under distinct ids are served, so what the refusal rejects is the
    // repeat and nothing else.
    let (status, body) = batch_put(
        &emulator,
        domain,
        "Visits",
        vec![
            item("visit-a", &object("v-a")),
            item("visit-b", &object("v-b")),
        ],
    )
    .await;
    assert_eq!(status, 200, "expected 200, got {status} {body:?}");
    assert_eq!(
        successful_ids(&body),
        vec!["visit-a".to_string(), "visit-b".to_string()],
        "expected both items to land, got {body:?}"
    );
    assert_eq!(
        objects_held(&emulator, domain),
        2,
        "expected the two accepted objects to be held"
    );
}

/// An `ObjectTypeName` the domain has not defined is reported by the ingest operations in
/// their own sentence, naming the member and the domain it was looked for in: the single put
/// refuses the call, the batch reports it per item.
///
/// The table spans the form of the undefined name, including one differing from a defined
/// type only in case.
#[tokio::test]
async fn an_undefined_object_type_is_reported_by_its_input_member() {
    let keys =
        json!({ "memberKey": [{ "StandardIdentifiers": ["PROFILE"], "FieldNames": ["member"] }] });
    let emulator = Emulator::new();
    let domain = "undefinedtypedom";
    emulator.create_domain(domain, 90).await;
    put_type(&emulator, domain, "Shipments", keys).await;
    let object = json!({ "customer": { "member": "M-1" } }).to_string();

    // (case, the ObjectTypeName the request carries). `typeName` is len 1..255 with
    // pattern ^[a-zA-Z_][a-zA-Z_0-9-]*$, so the last row sits on its maximum length.
    let rows: Vec<(&str, String)> = vec![
        ("a name no put defined", "Orders".to_string()),
        (
            "a name differing from a defined one only in case",
            "shipments".to_string(),
        ),
        (
            "a name at the modelled maximum length",
            format!("T{}", "o".repeat(254)),
        ),
    ];

    for (case, name) in rows {
        let expected = format!("The ObjectTypeName {name} is not found in the domain");

        let (status, body) = put_raw(&emulator, domain, &name, &object).await;
        assert_eq!(
            (status, error_code(&body), error_message(&body)),
            (404, "ResourceNotFoundException", expected.as_str()),
            "case {case:?}: expected 404 ResourceNotFoundException {expected:?}, \
             got {status} {body:?}"
        );

        let (status, body) = batch_put(&emulator, domain, &name, vec![item("one", &object)]).await;
        assert_eq!(status, 200, "case {case:?}: expected 200, got {status} {body:?}");
        assert_eq!(
            failed(&body),
            vec![("one".to_string(), 404, expected.clone())],
            "case {case:?}: expected the item failed with 404 {expected:?}, got {body:?}"
        );
    }

    // The defined type still ingests, so what the refusals above rejected is the name.
    let (status, body) = put_raw(&emulator, domain, "Shipments", &object).await;
    assert_eq!(status, 200, "expected the defined type to ingest, got {status} {body:?}");
}
