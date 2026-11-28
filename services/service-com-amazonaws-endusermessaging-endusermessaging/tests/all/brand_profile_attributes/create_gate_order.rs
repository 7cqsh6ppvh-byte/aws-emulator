// SPDX-License-Identifier: CC0-1.0

//! In which ORDER `CreateBrandProfileAttributes` answers its two classes of refusal.
//!
//! A child suite of `brand_profile_attributes`, which owns the wire harness and the
//! attribute tables; this file owns the reading of the order the create's gates run in.
//! Declared by its parent, because this crate's one test target declares the suites
//! directly under `tests/all/`.
//!
//! The rule under test, over a SET of inputs rather than one recorded request: the whole
//! REQUEST is read as a request before any of the addressed profile's state is consulted,
//! so a batch that is malformed — an entry carrying a member its own `attributeType` does
//! not take, a `category` outside the supported set, media of a file type this API does
//! not hold, both content members at once, or one `attributeName` listed twice, all of
//! which contradict what the request itself may say — is `400 ValidationException` naming
//! the first entry at fault, whatever the profile happens to hold; only a batch found
//! well-formed throughout is measured against the state it met, where a name the profile
//! already holds is `409 ConflictException`. Either way the batch is atomic: a refused
//! create stores nothing, and a later well-formed, non-colliding batch is served.
//!
//! The rows differ in which fault makes the request malformed, in where the colliding
//! entry sits relative to the malformed one (ahead of it, behind it, and being the very
//! same entry), in how many entries the batch carries, and in the attribute types
//! involved.

use base64::Engine as _;
use serde_json::{json, Value};

use super::{
    batch, media_location_required, one_content_member_only, Attribute, Emulator,
    ALREADY_EXISTS_MESSAGE, GIF, PNG,
};

/// The `category` catalog the refusal lists, from the one place this emulator states it
/// (`state::SUPPORTED_ATTRIBUTE_CATEGORIES`, the set `BrandProfileAttributeCategory`
/// documents as "validated against supported values at runtime"), so this suite cannot
/// drift from the gate.
fn supported_categories() -> String {
    service_com_amazonaws_endusermessaging_endusermessaging::state::SUPPORTED_ATTRIBUTE_CATEGORIES
        .join(", ")
}

/// The sentence a `category` outside that catalog is refused with: fixed text over the
/// value the request gave and the catalog itself.
fn invalid_category_message(category: &str) -> String {
    format!(
        "Invalid category '{category}'. Supported values: {}",
        supported_categories()
    )
}

/// The sentence media of a file type this API does not hold is refused with, over the set
/// it does hold.
fn unsupported_file_type_message(attribute_name: &str) -> String {
    format!("Unsupported file type for attribute '{attribute_name}'. Allowed: PDF, JPEG, PNG")
}

/// The sentence an entry offering a member its own type does not take is refused with.
fn member_not_taken_message(member: &str, attribute_type: &str, attribute_name: &str) -> String {
    format!("{member} cannot be provided for {attribute_type} attribute '{attribute_name}'")
}

/// The sentence a repeated `attributeName` is refused with.
fn duplicate_name_message(attribute_name: &str) -> String {
    format!("Duplicate attribute name: '{attribute_name}'")
}

/// An entry that is well-formed in itself and asks for a name the profile ALREADY holds:
/// on its own it is the state conflict, so a row carrying it is answered by whichever gate
/// runs first.
fn colliding_entry(taken: &str) -> Value {
    json!({
        "attributeName": taken,
        "attributeType": "TEXT",
        "attributeValue": "a second value for a name already stored",
    })
}

/// A well-formed entry that collides with nothing, used to pad a batch.
fn free_entry(name: &str) -> Value {
    json!({ "attributeName": name, "attributeType": "TEXT", "attributeValue": "free" })
}

/// One batch, with the refusal the rule says it must get.
struct Row {
    case: &'static str,
    body: Value,
    /// The JSONPointer `fieldList` must name: the entry's 0-based position in
    /// `attributes` and then the member at fault.
    pointer: &'static str,
    message: String,
}

/// Batches that are BOTH malformed and in conflict with the profile's state. `taken` is a
/// name the profile already holds.
fn malformed_and_colliding(taken: &str) -> Vec<Row> {
    vec![
        Row {
            case: "the colliding entry first, a name listed twice after it",
            body: json!({ "attributes": [
                colliding_entry(taken),
                free_entry("Twice"),
                free_entry("Twice"),
            ] }),
            pointer: "/attributes/2/attributeName",
            message: duplicate_name_message("Twice"),
        },
        Row {
            case: "the colliding entry first, an unsupported category after it",
            body: json!({ "attributes": [
                colliding_entry(taken),
                { "attributeName": "Promo", "attributeType": "TEXT", "attributeValue": "v",
                  "category": "PROMOTIONAL" },
            ] }),
            pointer: "/attributes/1/category",
            message: invalid_category_message("PROMOTIONAL"),
        },
        Row {
            case: "the colliding entry first, a differently cased supported category after it",
            body: json!({ "attributes": [
                colliding_entry(taken),
                { "attributeName": "Cased", "attributeType": "TEXT", "attributeValue": "v",
                  "category": "other" },
            ] }),
            pointer: "/attributes/1/category",
            message: invalid_category_message("other"),
        },
        Row {
            case: "the colliding entry first, media on a TEXT attribute after it",
            body: json!({ "attributes": [
                colliding_entry(taken),
                { "attributeName": "Inline", "attributeType": "TEXT",
                  "attachmentBody": base64::engine::general_purpose::STANDARD.encode(PNG) },
            ] }),
            pointer: "/attributes/1/attachmentBody",
            message: member_not_taken_message("attachmentBody", "TEXT", "Inline"),
        },
        Row {
            case: "the colliding entry first, media of a file type this API does not hold after it",
            body: json!({ "attributes": [
                colliding_entry(taken),
                { "attributeName": "Asset", "attributeType": "IMAGE",
                  "attachmentBody": base64::engine::general_purpose::STANDARD.encode(GIF) },
            ] }),
            pointer: "/attributes/1/attachmentBody",
            message: unsupported_file_type_message("Asset"),
        },
        Row {
            case: "a malformed entry first, the colliding entry behind it",
            body: json!({ "attributes": [
                { "attributeName": "Picture", "attributeType": "IMAGE",
                  "attributeValue": "not a location" },
                colliding_entry(taken),
            ] }),
            pointer: "/attributes/0/attributeValue",
            message: media_location_required("IMAGE", "Picture"),
        },
        Row {
            case: "the colliding entry is itself the malformed one, offered both content members",
            body: json!({ "attributes": [{
                "attributeName": taken,
                "attributeType": "TEXT",
                "attributeValue": "inline",
                "attachmentBody": base64::engine::general_purpose::STANDARD.encode(PNG),
            }] }),
            pointer: "/attributes/0/attributeValue",
            message: one_content_member_only(taken),
        },
        Row {
            case: "the colliding entry in the middle of a longer batch repeated at its end",
            body: json!({ "attributes": [
                free_entry("Padding One"),
                colliding_entry(taken),
                { "attributeName": "Logo", "attributeType": "IMAGE",
                  "attachmentBody": base64::engine::general_purpose::STANDARD.encode(PNG) },
                free_entry("Logo"),
            ] }),
            pointer: "/attributes/3/attributeName",
            message: duplicate_name_message("Logo"),
        },
    ]
}

/// A name the given profile holds an attribute under, created for the rows to collide
/// with.
async fn taken_name(em: &Emulator, profile: &str) -> &'static str {
    let name = "Already Stored";
    let stored = em
        .create_attributes(profile, batch(&[Attribute::text(name, Some("first"))]))
        .await;
    assert_eq!(
        stored.status, 200,
        "the colliding name must be stored first, got {} / {:?}",
        stored.status, stored.body
    );
    name
}

#[tokio::test]
async fn a_malformed_batch_is_refused_as_malformed_whatever_state_it_meets() {
    let em = Emulator::new();
    let profile = em.profile("Gate order owner").await;
    let taken = taken_name(&em, &profile).await;

    for row in malformed_and_colliding(taken) {
        let before = em.listed_names(&profile).await;
        let refused = em.create_attributes(&profile, row.body).await;
        assert_eq!(
            (refused.status, refused.error.as_deref()),
            (400, Some("ValidationException")),
            "case {:?}: expected 400 ValidationException, got {} / {:?}",
            row.case,
            refused.status,
            refused.body
        );
        assert_eq!(
            refused.string("message"),
            row.message,
            "case {:?}: expected message {:?}, got {:?}",
            row.case,
            row.message,
            refused.body
        );
        assert_eq!(
            refused.body["fieldList"],
            json!([{ "path": row.pointer, "message": row.message }]),
            "case {:?}: expected fieldList naming {:?}, got {:?}",
            row.case,
            row.pointer,
            refused.body
        );
        assert_eq!(
            em.listed_names(&profile).await,
            before,
            "case {:?}: a refused batch must create nothing",
            row.case
        );
    }
}

#[tokio::test]
async fn a_well_formed_batch_is_measured_against_the_state_it_meets() {
    // The other side of the order: with nothing wrong with the request itself, the name
    // the profile already holds is what refuses it, as the state conflict it is.
    let em = Emulator::new();
    let profile = em.profile("State gate owner").await;
    let taken = taken_name(&em, &profile).await;

    let cases: Vec<(&str, Value)> = vec![
        (
            "the colliding entry alone",
            json!({ "attributes": [colliding_entry(taken)] }),
        ),
        (
            "the colliding entry ahead of well-formed entries",
            json!({ "attributes": [
                colliding_entry(taken),
                free_entry("Behind One"),
                { "attributeName": "Behind Two", "attributeType": "IMAGE",
                  "attachmentBody": base64::engine::general_purpose::STANDARD.encode(PNG) },
            ] }),
        ),
        (
            "the colliding entry behind well-formed entries",
            json!({ "attributes": [
                free_entry("Ahead One"),
                { "attributeName": "Ahead Two", "attributeType": "DOCUMENT",
                  "attributeValue": "s3://media-bucket/terms.pdf" },
                colliding_entry(taken),
            ] }),
        ),
    ];

    for (case, body) in cases {
        let before = em.listed_names(&profile).await;
        let refused = em.create_attributes(&profile, body).await;
        assert_eq!(
            (refused.status, refused.error.as_deref()),
            (409, Some("ConflictException")),
            "case {case:?}: expected 409 ConflictException, got {} / {:?}",
            refused.status,
            refused.body
        );
        assert_eq!(
            refused.string("message"),
            ALREADY_EXISTS_MESSAGE,
            "case {case:?}: unexpected conflict message, got {:?}",
            refused.body
        );
        assert_eq!(
            refused.member("resourceType"),
            &json!("brand-profile-attribute"),
            "case {case:?}: unexpected resourceType, got {:?}",
            refused.body
        );
        assert!(
            refused.body["fieldList"].is_null(),
            "case {case:?}: a state conflict names no member, got {:?}",
            refused.body
        );
        assert_eq!(
            em.listed_names(&profile).await,
            before,
            "case {case:?}: a refused batch must create nothing"
        );
    }
}

#[tokio::test]
async fn a_free_batch_after_a_refused_one_is_served() {
    // Nothing a refused create touched is held against the next request: a batch whose
    // names the profile does not hold is served with the attributes it created, each
    // echoing its own name and type, whatever was refused before it.
    let em = Emulator::new();
    let profile = em.profile("Recovery owner").await;
    let taken = taken_name(&em, &profile).await;

    // One refusal of each class, ahead of the batch that must still be served.
    for row in malformed_and_colliding(taken) {
        let refused = em.create_attributes(&profile, row.body).await;
        assert_eq!(
            refused.status, 400,
            "case {:?}: expected the malformed batch to be refused, got {} / {:?}",
            row.case, refused.status, refused.body
        );
    }
    let conflicted = em
        .create_attributes(&profile, json!({ "attributes": [colliding_entry(taken)] }))
        .await;
    assert_eq!(
        conflicted.status, 409,
        "expected the colliding batch to be refused, got {} / {:?}",
        conflicted.status, conflicted.body
    );

    let wanted = [("Fresh Text", "TEXT"), ("Fresh Logo", "IMAGE")];
    let created = em
        .create_attributes(
            &profile,
            json!({ "attributes": [
                free_entry(wanted[0].0),
                { "attributeName": wanted[1].0, "attributeType": wanted[1].1,
                  "attachmentBody": base64::engine::general_purpose::STANDARD.encode(PNG) },
            ] }),
        )
        .await;
    assert_eq!(
        created.status, 200,
        "a batch colliding with nothing must be served, got {} / {:?}",
        created.status, created.body
    );
    let echoed: Vec<(String, String)> = created
        .attributes()
        .iter()
        .map(|attribute| {
            (
                attribute["attributeName"].as_str().unwrap_or_default().to_string(),
                attribute["attributeType"].as_str().unwrap_or_default().to_string(),
            )
        })
        .collect();
    let expected: Vec<(String, String)> = wanted
        .iter()
        .map(|(name, kind)| ((*name).to_string(), (*kind).to_string()))
        .collect();
    assert_eq!(
        echoed, expected,
        "the output must echo every created attribute in the order the request listed them, got {:?}",
        created.body
    );
    // And the created attributes are what a later read reports.
    let listed = em.listed_names(&profile).await;
    for (name, _) in &wanted {
        assert!(
            listed.contains(&(*name).to_string()),
            "attribute {name:?} must be listed after its create, got {listed:?}"
        );
    }
}
