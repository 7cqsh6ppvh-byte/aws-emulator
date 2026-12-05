// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for `DetectProfileObjectType`.
//!
//! The rule under test: the operation reports the `ProfileObjectType` mapping the objects
//! the request carried describe — at most one — computed member by member from those
//! objects. Every member carrying a scalar is one `Fields` entry named by the path it sits
//! at, whose `Source` is that path under `_source`; a member named after a member of the
//! standard profile model carries that member as its `Target`; a target the service indexes
//! a profile by becomes a `Keys` entry for that predefined key; `ContentType` follows the
//! target, and otherwise the values. An `Objects` entry that is not a serialized JSON
//! object is `BadRequestException` (400), a domain that is not stored is
//! `ResourceNotFoundException` (404), and detecting a mapping stores nothing.
//!
//! Every case goes through the real router, so what is asserted is the wire behaviour a
//! client sees. The HTTP plumbing and the create helpers are this crate's one test
//! harness, in `tests/all/domain_profile_lifecycle.rs`.

use serde_json::{json, Value};

use crate::domain_profile_lifecycle::{error_code, error_message, Emulator};

/// The sentence the service refuses an `Objects` entry that is not a serialized JSON
/// object with: one fixed text for the class, naming nothing of the request.
const NOT_A_JSON_OBJECT: &str = "Could not parse object string into Json.";

/// The most objects one request may carry — `Objects`' `@length` maximum.
const MAX_OBJECTS: usize = 5;

/// `DetectProfileObjectType` over the wire:
/// `POST /domains/{DomainName}/detect/object-types`, whose `Objects` are the objects
/// serialized as strings.
async fn detect(emulator: &Emulator, domain: &str, objects: &[Value]) -> (u16, Value) {
    let serialized: Vec<String> = objects.iter().map(Value::to_string).collect();
    detect_raw(emulator, domain, &serialized).await
}

/// `DetectProfileObjectType` with the `Objects` strings exactly as given, so a case can
/// send text that is not a serialized object at all.
async fn detect_raw(emulator: &Emulator, domain: &str, objects: &[String]) -> (u16, Value) {
    emulator
        .post(
            &format!("/domains/{domain}/detect/object-types"),
            json!({ "Objects": objects }),
        )
        .await
}

/// The one mapping a successful detection reports, asserting the call succeeded and that
/// "a maximum of one mapping is supported" held.
fn one_mapping(case: &str, status: u16, body: &Value) -> Value {
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200, got {status} {body:?}"
    );
    let detected = body
        .get("DetectedProfileObjectTypes")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("case {case:?}: no DetectedProfileObjectTypes in {body:?}"));
    assert_eq!(
        detected.len(),
        1,
        "case {case:?}: expected exactly one detected mapping, got {detected:?}"
    );
    detected
        .first()
        .expect("the mapping just counted")
        .clone()
}

/// One `Fields` entry as the detection reports it for a member at `path`.
fn field(path: &str, target: Option<&str>, content_type: &str) -> (String, Value) {
    let mut entry = json!({
        "Source": format!("_source.{path}"),
        "ContentType": content_type,
    });
    if let Some(target) = target {
        entry["Target"] = json!(target);
    }
    (path.to_string(), entry)
}

/// A `Keys` entry: the predefined key, fed by the named fields, tying an object to a
/// profile.
fn key(key_name: &str, field_names: &[&str]) -> (String, Value) {
    (
        key_name.to_string(),
        json!([{ "StandardIdentifiers": ["PROFILE"], "FieldNames": field_names }]),
    )
}

/// The mapping a case expects, assembled from its fields, keys and timestamp format.
fn mapping(
    fields: Vec<(String, Value)>,
    keys: Vec<(String, Value)>,
    timestamp_format: Option<&str>,
) -> Value {
    let mut expected = json!({ "Fields": Value::Object(fields.into_iter().collect()) });
    if !keys.is_empty() {
        expected["Keys"] = Value::Object(keys.into_iter().collect());
    }
    if let Some(format) = timestamp_format {
        expected["SourceLastUpdatedTimestampFormat"] = json!(format);
    }
    expected
}

/// The mapping itself, over a table of object sets that differ in what they describe: the
/// members of the standard profile model, members the model has no member for, nested
/// objects, members a `fieldName` cannot name, the most objects a request may carry, and an
/// object carrying the source's own last-updated timestamp.
#[tokio::test]
async fn the_detected_mapping_follows_the_members_of_the_given_objects() {
    let emulator = Emulator::new();
    emulator.create_domain("detectdom", 30).await;

    // `fieldName` is `@length` 1..64, so a 64-character member is nameable and a
    // 65-character one is not.
    let longest_name = "L".repeat(64);
    let past_longest_name = "P".repeat(65);

    let rows: Vec<(&str, Vec<Value>, Value)> = vec![
        (
            "a flat object of standard profile members",
            vec![json!({
                "FirstName": "Dana",
                "LastName": "Okafor",
                "EmailAddress": "dana.okafor@example.com",
                "PhoneNumber": "+1 555 0100",
                "AccountNumber": "A-1001",
            })],
            mapping(
                vec![
                    field("FirstName", Some("_profile.FirstName"), "NAME"),
                    field("LastName", Some("_profile.LastName"), "NAME"),
                    field(
                        "EmailAddress",
                        Some("_profile.EmailAddress"),
                        "EMAIL_ADDRESS",
                    ),
                    field("PhoneNumber", Some("_profile.PhoneNumber"), "PHONE_NUMBER"),
                    field("AccountNumber", Some("_profile.AccountNumber"), "STRING"),
                ],
                vec![
                    key("_account", &["AccountNumber"]),
                    key("_email", &["EmailAddress"]),
                    key("_phone", &["PhoneNumber"]),
                ],
                None,
            ),
        ),
        (
            "members the standard profile model has no member for",
            vec![json!({ "loyaltyTier": "GOLD", "points": 1200, "vip": true })],
            mapping(
                vec![
                    field("loyaltyTier", None, "STRING"),
                    field("points", None, "NUMBER"),
                    field("vip", None, "STRING"),
                ],
                vec![],
                None,
            ),
        ),
        (
            "nested objects, whose own members are the data",
            vec![json!({
                "Address": { "City": "Lagos", "PostalCode": "SW1A 1AA" },
                "MailingAddress": { "Country": "NG" },
                "meta": { "source": "crm", "rows": [1, 2], "note": null },
            })],
            mapping(
                vec![
                    field("Address.City", Some("_profile.Address.City"), "STRING"),
                    field(
                        "Address.PostalCode",
                        Some("_profile.Address.PostalCode"),
                        "STRING",
                    ),
                    field(
                        "MailingAddress.Country",
                        Some("_profile.MailingAddress.Country"),
                        "STRING",
                    ),
                    field("meta.source", None, "STRING"),
                ],
                vec![],
                None,
            ),
        ),
        (
            "an object whose member names a field name cannot carry",
            vec![Value::Object(
                [
                    ("first name".to_string(), json!("Dana")),
                    ("price$".to_string(), json!(10)),
                    (longest_name.clone(), json!("kept")),
                    (past_longest_name.clone(), json!("dropped")),
                    ("ok-name.2".to_string(), json!("kept")),
                ]
                .into_iter()
                .collect(),
            )],
            mapping(
                vec![
                    field(&longest_name, None, "STRING"),
                    field("ok-name.2", None, "STRING"),
                ],
                vec![],
                None,
            ),
        ),
        (
            "the most objects one request may carry, each describing one member",
            vec![
                json!({ "FirstName": "Ada" }),
                json!({ "LastName": "Byron" }),
                json!({ "BusinessEmailAddress": "ada@example.org" }),
                json!({ "MobilePhoneNumber": "+15550133" }),
                json!({ "BirthDate": "1815-12-10" }),
            ],
            mapping(
                vec![
                    field("FirstName", Some("_profile.FirstName"), "NAME"),
                    field("LastName", Some("_profile.LastName"), "NAME"),
                    field(
                        "BusinessEmailAddress",
                        Some("_profile.BusinessEmailAddress"),
                        "EMAIL_ADDRESS",
                    ),
                    field(
                        "MobilePhoneNumber",
                        Some("_profile.MobilePhoneNumber"),
                        "PHONE_NUMBER",
                    ),
                    field("BirthDate", Some("_profile.BirthDate"), "STRING"),
                ],
                vec![
                    key("_email", &["BusinessEmailAddress"]),
                    key("_phone", &["MobilePhoneNumber"]),
                ],
                None,
            ),
        ),
        (
            "objects carrying the source's own last-updated timestamp",
            vec![
                json!({ "sourceLastUpdatedTimestamp": "2026-03-04T05:06:07Z", "FirstName": "Ola" }),
                json!({ "sourceLastUpdatedTimestamp": "2026-11-27T12:58:22Z", "FirstName": "Kofi" }),
            ],
            mapping(
                vec![
                    field("sourceLastUpdatedTimestamp", None, "STRING"),
                    field("FirstName", Some("_profile.FirstName"), "NAME"),
                ],
                vec![],
                Some("yyyy-MM-dd'T'HH:mm:ss'Z'"),
            ),
        ),
        (
            "an email and a telephone number the model has no member for",
            vec![json!({
                "contactEmail": "support@example.co.uk",
                "contactPhone": "(555) 010-0199",
                "extension": "4021",
            })],
            mapping(
                vec![
                    field("contactEmail", None, "EMAIL_ADDRESS"),
                    field("contactPhone", None, "PHONE_NUMBER"),
                    field("extension", None, "NUMBER"),
                ],
                vec![],
                None,
            ),
        ),
    ];

    for (case, objects, expected) in rows {
        assert!(
            objects.len() <= MAX_OBJECTS,
            "case {case:?}: the table may not send more objects than the model admits"
        );
        let (status, body) = detect(&emulator, "detectdom", &objects).await;
        let detected = one_mapping(case, status, &body);
        assert_eq!(
            detected, expected,
            "case {case:?}: expected the mapping {expected:?} for {objects:?}, got {detected:?}"
        );
    }
}

/// The format reported for the source's last-updated timestamp, over the spellings the
/// detection recognises, a spelling it does not, and a value shaped like a date but outside
/// the calendar — and over a date in a member that is NOT that timestamp, which reports no
/// format at all.
#[tokio::test]
async fn the_reported_timestamp_format_is_the_one_the_source_timestamp_is_written_in() {
    let emulator = Emulator::new();
    emulator.create_domain("stampdom", 30).await;

    let rows: Vec<(&str, &str, Option<&str>)> = vec![
        (
            "a second-resolution instant",
            "2026-03-04T05:06:07Z",
            Some("yyyy-MM-dd'T'HH:mm:ss'Z'"),
        ),
        (
            "an instant with milliseconds",
            "2026-03-04T05:06:07.089Z",
            Some("yyyy-MM-dd'T'HH:mm:ss.SSS'Z'"),
        ),
        (
            "an instant with no zone",
            "2026-03-04T05:06:07",
            Some("yyyy-MM-dd'T'HH:mm:ss"),
        ),
        (
            "a space-separated instant",
            "2026-03-04 05:06:07",
            Some("yyyy-MM-dd HH:mm:ss"),
        ),
        ("a plain date", "2026-03-04", Some("yyyy-MM-dd")),
        ("a month-first date", "03/04/2026", Some("MM/dd/yyyy")),
        ("an instant outside the calendar", "2026-13-34", None),
        ("an hour outside the clock", "2026-03-04 25:06:07", None),
        ("an identifier shaped like neither", "INV-2026-0003", None),
        ("an instant with an offset", "2026-03-04T05:06:07+01:00", None),
    ];

    for (case, written, expected) in rows {
        let (status, body) = detect(
            &emulator,
            "stampdom",
            &[json!({ "sourceLastUpdatedTimestamp": written })],
        )
        .await;
        let detected = one_mapping(case, status, &body);
        assert_eq!(
            detected
                .get("SourceLastUpdatedTimestampFormat")
                .and_then(Value::as_str),
            expected,
            "case {case:?}: expected the format {expected:?} for {written:?}, got {detected:?}"
        );

        // The same text in any other member is data the object carries, not the source's
        // own clock, so no format is reported for it.
        let (status, body) = detect(
            &emulator,
            "stampdom",
            &[json!({ "signedUpOn": written, "FirstName": "Dana" })],
        )
        .await;
        let detected = one_mapping(case, status, &body);
        assert_eq!(
            detected.get("SourceLastUpdatedTimestampFormat"),
            None,
            "case {case:?}: a date in another member must report no format, got {detected:?}"
        );
    }
}

/// The refusals: an entry that is not a serialized JSON object, a count outside the
/// modelled bounds, and a domain that is not stored.
#[tokio::test]
async fn detection_refuses_input_it_cannot_detect_a_mapping_from() {
    let emulator = Emulator::new();
    emulator.create_domain("refusedom", 30).await;

    let valid = json!({ "FirstName": "Dana" }).to_string();
    let not_objects: Vec<(&str, Vec<String>)> = vec![
        ("text that is not JSON at all", vec!["not json".to_string()]),
        (
            "a truncated object",
            vec!["{\"FirstName\": \"Dana\"".to_string()],
        ),
        (
            "a JSON array",
            vec!["[{\"FirstName\": \"Dana\"}]".to_string()],
        ),
        ("a JSON string", vec!["\"FirstName\"".to_string()]),
        ("a JSON number", vec!["42".to_string()]),
        ("a JSON null", vec!["null".to_string()]),
        (
            "one bad entry beside good ones",
            vec![valid.clone(), "{,}".to_string(), valid.clone()],
        ),
    ];

    for (case, objects) in not_objects {
        let (status, body) = detect_raw(&emulator, "refusedom", &objects).await;
        assert_eq!(
            (status, error_code(&body)),
            (400, "BadRequestException"),
            "case {case:?}: expected a 400 BadRequestException for {objects:?}, \
             got {status} {body:?}"
        );
        assert_eq!(
            error_message(&body),
            NOT_A_JSON_OBJECT,
            "case {case:?}: expected the fixed refusal sentence, got {body:?}"
        );
    }

    // `Objects` is `@length` 1..5: the bounds are accepted and a count past either is
    // refused as the service's one client-input error. The clause names the member and the
    // bound it broke and states NO value: `Objects` is `@sensitive`, so the objects a
    // caller submitted are never echoed back.
    let counts: Vec<(&str, usize, u16, &str)> = vec![
        (
            "no objects at all",
            0,
            400,
            "Member must have length greater than or equal to 1",
        ),
        ("one object, the fewest a request may carry", 1, 200, ""),
        (
            "five objects, the most a request may carry",
            MAX_OBJECTS,
            200,
            "",
        ),
        (
            "six objects, one past the most",
            MAX_OBJECTS + 1,
            400,
            "Member must have length less than or equal to 5",
        ),
    ];
    for (case, count, expected_status, requirement) in counts {
        let objects: Vec<Value> = (0..count)
            .map(|index| json!({ "FirstName": format!("Name{index}") }))
            .collect();
        let (status, body) = detect(&emulator, "refusedom", &objects).await;
        assert_eq!(
            status, expected_status,
            "case {case:?}: expected HTTP {expected_status}, got {status} {body:?}"
        );
        if expected_status == 400 {
            assert_eq!(
                error_code(&body),
                "BadRequestException",
                "case {case:?}: expected BadRequestException, got {body:?}"
            );
            assert_eq!(
                error_message(&body),
                format!(
                    "1 validation error detected: Value at 'objects' failed to satisfy \
                     constraint: {requirement}"
                ),
                "case {case:?}: expected the bound it broke and no value echoed, got {body:?}"
            );
        }
    }

    // A domain that is not stored: the refusal names the resource kind and the name the
    // request carried.
    for domain in ["nevercreated", "refusedom-2"] {
        let (status, body) = detect(&emulator, domain, &[json!({ "FirstName": "Dana" })]).await;
        assert_eq!(
            (status, error_code(&body)),
            (404, "ResourceNotFoundException"),
            "case {domain:?}: expected a 404 ResourceNotFoundException, got {status} {body:?}"
        );
        assert_eq!(
            error_message(&body),
            format!("Domain {domain} is not found"),
            "case {domain:?}: expected the absent-domain sentence, got {body:?}"
        );
    }
}

/// The detected mapping is a definition the service accepts: put as an object type it is
/// stored and read back unchanged, and an object the detection was run on, ingested through
/// it, ties to the profile the detected keys name and carries its data onto that profile's
/// members.
#[tokio::test]
async fn the_detected_mapping_is_an_object_type_the_service_ingests_through() {
    let emulator = Emulator::new();
    emulator.create_domain("ingestdom", 30).await;

    let object = json!({
        "EmailAddress": "ada@example.org",
        "FirstName": "Ada",
        "LastName": "Byron",
        "loyaltyTier": "GOLD",
    });
    let (status, body) = detect(&emulator, "ingestdom", std::slice::from_ref(&object)).await;
    let detected = one_mapping("the detected definition", status, &body);

    // The detection's own output, handed straight to `PutProfileObjectType`. The type
    // allows profile creation, so an object no profile claims yet is what the detected
    // targets are read through.
    let mut definition =
        json!({ "Description": "detected from sample objects", "AllowProfileCreation": true });
    for member in ["Fields", "Keys", "SourceLastUpdatedTimestampFormat"] {
        if let Some(value) = detected.get(member) {
            definition[member] = value.clone();
        }
    }
    let (status, stored) = emulator
        .send(
            "PUT",
            "/domains/ingestdom/object-types/Detected_Type",
            Some(definition.clone()),
        )
        .await;
    assert_eq!(
        status, 200,
        "case \"put the detected definition\": expected 200, got {status} {stored:?}"
    );
    let (status, read) = emulator
        .send("GET", "/domains/ingestdom/object-types/Detected_Type", None)
        .await;
    assert_eq!(
        status, 200,
        "case \"read the detected definition\": expected 200, got {status} {read:?}"
    );
    assert_eq!(
        read.get("Fields"),
        detected.get("Fields"),
        "case \"read the detected definition\": expected the detected Fields, got {read:?}"
    );
    assert_eq!(
        read.get("Keys"),
        detected.get("Keys"),
        "case \"read the detected definition\": expected the detected Keys, got {read:?}"
    );

    // Ingesting one of the objects the detection was run on: the detected keys claim no
    // profile yet, so the detected targets are what the inferred profile is built from.
    let (status, put) = emulator
        .send(
            "PUT",
            "/domains/ingestdom/profiles/objects",
            Some(json!({
                "ObjectTypeName": "Detected_Type",
                "Object": object.to_string(),
            })),
        )
        .await;
    assert_eq!(
        status, 200,
        "case \"ingest through the detected definition\": expected 200, got {status} {put:?}"
    );

    // The detected targets carried the object's data onto the profile it tied to, and the
    // detected `_email` key is what finds that profile.
    let (status, found) = emulator
        .search(
            "ingestdom",
            json!({ "KeyName": "_email", "Values": ["ada@example.org"] }),
            "",
        )
        .await;
    assert_eq!(
        status, 200,
        "case \"the mapped profile\": expected 200, got {status} {found:?}"
    );
    let profile = found
        .get("Items")
        .and_then(Value::as_array)
        .and_then(|items| items.first())
        .cloned()
        .unwrap_or(Value::Null);
    assert_eq!(
        (
            profile.get("FirstName").and_then(Value::as_str),
            profile.get("LastName").and_then(Value::as_str),
            profile.get("EmailAddress").and_then(Value::as_str),
        ),
        (Some("Ada"), Some("Byron"), Some("ada@example.org")),
        "case \"the mapped profile\": expected the detected targets to carry the object's \
         data, got {profile:?}"
    );
    let profile_id = profile
        .get("ProfileId")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case \"the mapped profile\": no ProfileId in {profile:?}"));

    let (status, listed) = emulator
        .post(
            "/domains/ingestdom/profiles/objects",
            json!({ "ObjectTypeName": "Detected_Type", "ProfileId": profile_id }),
        )
        .await;
    assert_eq!(
        status, 200,
        "case \"the ingested object\": expected 200, got {status} {listed:?}"
    );
    let items = listed
        .get("Items")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    assert_eq!(
        items.len(),
        1,
        "case \"the ingested object\": the detected keys must tie the object to the \
         profile, got {listed:?}"
    );
}

/// Detecting a mapping REPORTS: it defines no object type, leaves the domain exactly as it
/// found it, and two detections of the same objects answer alike.
#[tokio::test]
async fn detection_changes_nothing_a_later_caller_sees() {
    let emulator = Emulator::new();
    emulator.create_domain("readonlydom", 30).await;

    let objects = [
        json!({ "EmailAddress": "dana@example.com", "FirstName": "Dana" }),
        json!({ "PhoneNumber": "+1 555 0100" }),
    ];

    let (status, before) = emulator.send("GET", "/domains/readonlydom", None).await;
    assert_eq!(
        status, 200,
        "case \"the domain before detecting\": expected 200, got {status} {before:?}"
    );

    let (status, first) = detect(&emulator, "readonlydom", &objects).await;
    assert_eq!(
        status, 200,
        "case \"the first detection\": expected 200, got {status} {first:?}"
    );
    let (status, again) = detect(&emulator, "readonlydom", &objects).await;
    assert_eq!(
        (status, &again),
        (200, &first),
        "case \"the second detection\": two detections of the same objects must be \
         identical, got {first:?} then {again:?}"
    );

    let (status, after) = emulator.send("GET", "/domains/readonlydom", None).await;
    assert_eq!(
        (status, &after),
        (200, &before),
        "case \"the domain after detecting\": a detection must leave the domain as it \
         found it, got {before:?} then {after:?}"
    );

    // Nothing was DEFINED: the mapping is reported, never stored under a name, so every
    // name a caller could look for is still absent.
    for name in ["FirstName", "Detected_Type", "EmailAddress"] {
        let (status, read) = emulator
            .send("GET", &format!("/domains/readonlydom/object-types/{name}"), None)
            .await;
        assert_eq!(
            (status, error_code(&read)),
            (404, "ResourceNotFoundException"),
            "case {name:?}: a detection must define no object type, got {status} {read:?}"
        );
    }
}
