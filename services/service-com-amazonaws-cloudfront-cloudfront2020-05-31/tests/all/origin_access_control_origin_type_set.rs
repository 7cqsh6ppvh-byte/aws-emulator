// SPDX-License-Identifier: CC0-1.0

//! The ORIGIN TYPES an origin access control is for: the set this service admits, checked
//! against the model it is declared from and against the wire it produces.
//!
//! The rule asserted here: the values an enumerated member admits, reports and STATES in its
//! constraint refusal are the values this service's own model declares for that type — the
//! published snapshot plus the overlay beside it (`smithy-model/local-additions.json`, see
//! `smithy-model/LOCAL-ADDITIONS.md`), which restates what the snapshot declares EXACTLY and
//! adds only what the service admits beyond it. So every value of the set is an origin type a
//! create and an update store and every read reports back, a value outside the set is refused
//! with the whole set stated, and nothing of the restatement — a member, a target, a trait, a
//! value — may drift from the snapshot unnoticed.
//!
//! The rows span what the rule generalises over on both halves:
//!
//! * the model: WHICH shape the overlay restates (the configuration a create and an update
//!   submit, the summary a listing reports, the enumerated origin type itself, the two other
//!   enums the configuration carries and the string its text members target) and WHAT it
//!   restates of each (member names, targets, `@required` traits, enum values);
//! * the wire: WHICH admitted origin type is configured (every value of the set), the
//!   OPERATION that carries it (`CreateOriginAccessControl` and `UpdateOriginAccessControl`)
//!   and the read that reports it back (`GetOriginAccessControl`,
//!   `GetOriginAccessControlConfig`, `ListOriginAccessControls`), and how a value OUTSIDE the
//!   set is spelled (an admitted value miscased, a name no origin type carries, an admitted
//!   value with trailing text, the empty value).
//!
//! The one thing the model halves cannot compare is the traits codegen does not read: the
//! overlay restates what the generated types are built from — targets, types, enum values and
//! the `smithy.api` traits the validating walk enforces — so prose documentation is dropped
//! from both sides before they are compared. An enum's MEMBER NAMES are not compared either:
//! what reaches the wire and the refusal is a member's `@enumValue`, which is what the sets
//! below are read from.
//!
//! When a refreshed snapshot declares the API Gateway origin type itself, this suite fails and
//! the local declaration should give way to the modelled shape — which is the point: the
//! overlay exists only for what the snapshot does not carry.
//!
//! The harness (the router, the request helpers and the element scanner) is the distribution
//! and origin access control suites', reused rather than copied.

use serde_json::{Map, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_cloudfront_cloudfront2020_05_31::ops::types::ADMITTED_ORIGIN_ACCESS_CONTROL_ORIGIN_TYPES;

use crate::distribution_lifecycle::{call, emulator, Answer, API_VERSION};
use crate::origin_access_control_lifecycle::{create_control, get_control, list_controls};

/// The published model snapshot this crate is generated from, embedded at compile time so the
/// local declaration is checked against the model rather than against a copy of it.
const SNAPSHOT: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/smithy-model/com-amazonaws-cloudfront-cloudfront2020-05-31.json"
));

/// The overlay model the local declarations are generated from, embedded for the same reason:
/// what it restates of the snapshot must still match it.
const OVERLAY: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/smithy-model/local-additions.json"
));

/// The enumerated shape the overlay restates with a value of its own, and that value: the
/// origin type, which the snapshot declares without the API Gateway origin.
const RESTATED_WITH_LOCAL_VALUES: &[(&str, &str)] = &[(
    "com.amazonaws.cloudfront#OriginAccessControlOriginTypes",
    "execute-api",
)];

/// Every shape a local type is declared from: the configuration a create and an update submit
/// and every read reports, and the summary a listing reports.
const DECLARED_FROM_OVERLAY: &[&str] = &[
    "com.amazonaws.cloudfront#OriginAccessControlConfig",
    "com.amazonaws.cloudfront#OriginAccessControlSummary",
];

/// The code this service answers a request whose published schema it cannot read with; a value
/// outside an enum's value set is one of those.
const MALFORMED_XML: &str = "MalformedXML";

/// The member path a refusal names the origin type by: the member of the configuration the
/// operation binds to its payload.
const MEMBER_PATH: &str = "originAccessControlConfig.originAccessControlOriginType";

/// The order this service STATES the origin type's value set in — the object store first, then
/// the API and the compute origins and the media ones last (`src/service/envelope.rs`), which
/// is not the order the model declares them in.
const STATED_SET: &str = "s3, execute-api, lambda, mediastore, mediapackagev2";

// =============================================================================
// 1. The overlay restates the snapshot exactly, but for the value it adds
// =============================================================================

/// The `shapes` object of one model document.
fn model_shapes(document: &str) -> Value {
    serde_json::from_str::<Value>(document)
        .expect("the model is JSON")
        .get("shapes")
        .expect("the model carries a shapes object")
        .clone()
}

/// The traits one declaration states that codegen reads, as a map — empty where it states none
/// of them.
///
/// What is kept is the `smithy.api` namespace: the `@enumValue`, `@required` and naming traits
/// the validating walk and the codec read. What is dropped is prose documentation, which
/// nothing reads off the overlay.
fn read_traits(declaration: &Value) -> Map<String, Value> {
    declaration["traits"]
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(trait_id, _)| trait_id.starts_with("smithy.api#"))
        .filter(|(trait_id, _)| trait_id.as_str() != "smithy.api#documentation")
        .map(|(trait_id, value)| (trait_id.clone(), value.clone()))
        .collect()
}

/// The declaration of one member, as codegen reads it: its target and the traits above.
fn as_read(declaration: &Value) -> Value {
    match declaration {
        Value::Null => Value::Null,
        _ => {
            let mut read = Map::new();
            read.insert("target".to_string(), declaration["target"].clone());
            read.insert("traits".to_string(), Value::Object(read_traits(declaration)));
            Value::Object(read)
        }
    }
}

/// The traits one declaration states, `Null` where it states none but documentation.
fn traits_of(declaration: &Value) -> Value {
    match Value::Object(read_traits(declaration)) {
        Value::Object(traits) if traits.is_empty() => Value::Null,
        other => other,
    }
}

/// Whether `declared` is an enumerated type.
fn is_an_enum(declared: &Value) -> bool {
    declared["type"] == Value::String("enum".to_string())
}

/// The `@enumValue` of every member of one enumerated declaration, sorted — the values that
/// reach the wire, which is what a member targeting the enum is validated and refused against.
/// A member name is not one of them: Smithy member names cannot spell a value carrying a dash.
fn enum_values(declared: &Value) -> Vec<String> {
    let mut values: Vec<String> = declared["members"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(member, declaration)| {
            declaration["traits"]["smithy.api#enumValue"]
                .as_str()
                .unwrap_or_else(|| panic!("member {member} declares no enum value"))
                .to_string()
        })
        .collect();
    values.sort_unstable();
    values
}

/// The local value the overlay adds to `shape_id`, or `None` for a shape it restates without
/// adding one.
fn local_value_of(shape_id: &str) -> Option<&'static str> {
    RESTATED_WITH_LOCAL_VALUES
        .iter()
        .find(|(shape, _)| *shape == shape_id)
        .map(|(_, value)| *value)
}

#[test]
fn the_overlay_restates_the_snapshot_exactly_but_for_the_value_it_adds() {
    let snapshot = model_shapes(SNAPSHOT);
    let overlay = model_shapes(OVERLAY);
    let restated = overlay
        .as_object()
        .expect("the overlay carries a shapes object");

    for (shape_id, declared) in restated {
        let case = shape_id.as_str();
        let modelled = &snapshot[case];
        assert!(
            !modelled.is_null(),
            "case {case}: the overlay restates a shape the snapshot does not declare"
        );
        assert_eq!(
            declared["type"], modelled["type"],
            "case {case}: expected the type the snapshot gives it, got {}",
            declared["type"]
        );
        // The traits of the SHAPE are the ones the validating walk enforces for every member
        // that targets it, so they must be the snapshot's own.
        assert_eq!(
            traits_of(declared),
            traits_of(modelled),
            "case {case}: expected the traits the snapshot states for it, got {}",
            declared["traits"]
        );

        if is_an_enum(declared) {
            // What an enum is read for is the SET of values its members carry: the snapshot's
            // own, plus the one value this service admits beyond them and nothing else.
            let mut expected = enum_values(modelled);
            if let Some(local) = local_value_of(case) {
                expected.push(local.to_string());
                expected.sort_unstable();
            }
            let stated = enum_values(declared);
            assert_eq!(
                stated, expected,
                "case {case}: expected the snapshot's values plus only what the service admits \
                 beyond them, got {stated:?}"
            );
            assert!(
                !enum_values(modelled).contains(&local_value_of(case).unwrap_or("").to_string()),
                "case {case}: the snapshot now declares {:?}, so the local declaration should \
                 give way to the modelled one",
                local_value_of(case)
            );
            continue;
        }

        let modelled_members = modelled["members"].as_object().cloned().unwrap_or_default();
        let declared_members = declared["members"].as_object().cloned().unwrap_or_default();
        for (member, restated_member) in &declared_members {
            assert_eq!(
                as_read(restated_member),
                as_read(&modelled_members[member]),
                "case {case}: member {member} must be restated as the snapshot declares it, got \
                 {restated_member}"
            );
        }
        // Nothing the snapshot declares may be dropped: a member left out would be dropped
        // from the wire.
        let dropped: Vec<&String> = modelled_members
            .keys()
            .filter(|member| !declared_members.contains_key(*member))
            .collect();
        assert!(
            dropped.is_empty(),
            "case {case}: every modelled member must be restated, dropped {dropped:?}"
        );
        let added: Vec<&str> = declared_members
            .keys()
            .filter(|member| !modelled_members.contains_key(*member))
            .map(String::as_str)
            .collect();
        assert!(
            added.is_empty(),
            "case {case}: a structure gains no member from the overlay, added {added:?}"
        );
    }

    // Every shape a local type is declared from is restated by the overlay, and so is every
    // shape the overlay adds a value to.
    for shape_id in DECLARED_FROM_OVERLAY {
        assert!(
            restated.contains_key(*shape_id),
            "case {shape_id}: the overlay must restate the shape its local type is declared from"
        );
    }
    for (shape_id, local) in RESTATED_WITH_LOCAL_VALUES {
        assert!(
            restated.contains_key(*shape_id),
            "case {shape_id}: the overlay must restate the shape it adds {local} to"
        );
    }
}

#[test]
fn the_value_catalogue_is_the_overlays_own_set() {
    // The catalogue the crate names the admitted origin types by is written out beside the
    // types it belongs to, so it is held to the overlay's own enum values rather than to
    // whatever the service happens to accept.
    let overlay = model_shapes(OVERLAY);
    let (enum_shape, _) = RESTATED_WITH_LOCAL_VALUES[0];
    let declared = enum_values(&overlay[enum_shape]);
    let catalogue: Vec<String> = ADMITTED_ORIGIN_ACCESS_CONTROL_ORIGIN_TYPES
        .iter()
        .map(|value| (*value).to_string())
        .collect();
    assert_eq!(
        catalogue, declared,
        "case \"the origin type catalogue\": expected the overlay's value set {declared:?}, got \
         {catalogue:?}"
    );
}

// =============================================================================
// 2. The set on the wire: every admitted value stored and reported back
// =============================================================================

/// The `OriginAccessControlConfig` document a client submits for `name` and `origin_type`.
fn config_xml(name: &str, origin_type: &str) -> String {
    format!(
        "<OriginAccessControlConfig \
         xmlns=\"http://cloudfront.amazonaws.com/doc/{API_VERSION}/\">\
         <Name>{name}</Name><Description>the origin type set suite</Description>\
         <SigningProtocol>sigv4</SigningProtocol><SigningBehavior>always</SigningBehavior>\
         <OriginAccessControlOriginType>{origin_type}</OriginAccessControlOriginType>\
         </OriginAccessControlConfig>"
    )
}

/// `PUT /2020-05-31/origin-access-control/{Id}/config` at version `etag`.
async fn update_control(router: &MultiServiceRouter, id: &str, body: &str, etag: &str) -> Answer {
    call(
        router,
        "PUT",
        &format!("/{API_VERSION}/origin-access-control/{id}/config"),
        Some(body),
        Some(etag),
    )
    .await
}

/// `GET /2020-05-31/origin-access-control/{Id}/config`.
async fn get_control_config(router: &MultiServiceRouter, id: &str) -> Answer {
    call(
        router,
        "GET",
        &format!("/{API_VERSION}/origin-access-control/{id}/config"),
        None,
        None,
    )
    .await
}

/// The origin type the summary of `id` in a listing reports, or `None` when the listing carries
/// no summary of that control.
fn listed_origin_type(listed: &Answer, id: &str) -> Option<String> {
    listed
        .root()
        .at("Items")?
        .children_named("OriginAccessControlSummary")
        .iter()
        .find(|summary| summary.text_at("Id") == Some(id))
        .and_then(|summary| summary.text_at("OriginAccessControlOriginType"))
        .map(str::to_string)
}

#[tokio::test]
async fn every_admitted_origin_type_is_stored_by_a_create_and_reported_by_every_read() {
    let router = emulator();

    for origin_type in ADMITTED_ORIGIN_ACCESS_CONTROL_ORIGIN_TYPES {
        let case = format!("a control for {origin_type}");
        let created = create_control(&router, &config_xml(&format!("oac-{origin_type}"), origin_type))
            .await;
        assert_eq!(
            created.status, 201,
            "case {case:?}: an admitted origin type must be stored, got {} with {}",
            created.status, created.raw
        );
        let id = created.root().text_at("Id").unwrap_or_default().to_string();
        let etag = created.header("etag").to_string();
        assert_eq!(
            created.root().find_text("OriginAccessControlOriginType"),
            Some(*origin_type),
            "case {case:?}: expected the create to report the submitted origin type, got {}",
            created.raw
        );

        // The round trip: the record the create minted is what each read answers from.
        let read = get_control(&router, &id).await;
        assert_eq!(
            (read.status, read.root().find_text("OriginAccessControlOriginType")),
            (200, Some(*origin_type)),
            "case {case:?}: expected GetOriginAccessControl to report {origin_type}, got {}",
            read.raw
        );
        let config = get_control_config(&router, &id).await;
        assert_eq!(
            (
                config.status,
                config.root().find_text("OriginAccessControlOriginType")
            ),
            (200, Some(*origin_type)),
            "case {case:?}: expected GetOriginAccessControlConfig to report {origin_type}, got {}",
            config.raw
        );
        let listed = list_controls(&router, "").await;
        assert_eq!(
            listed_origin_type(&listed, &id).as_deref(),
            Some(*origin_type),
            "case {case:?}: expected the listing to summarise {origin_type}, got {}",
            listed.raw
        );

        // And the UPDATE carries the same set: the control is moved onto every other admitted
        // origin type in turn, and each one is what the read after it reports.
        let mut version = etag;
        for moved_to in ADMITTED_ORIGIN_ACCESS_CONTROL_ORIGIN_TYPES {
            let case = format!("{case} moved to {moved_to}");
            let updated = update_control(
                &router,
                &id,
                &config_xml(&format!("oac-{origin_type}"), moved_to),
                &version,
            )
            .await;
            assert_eq!(
                updated.status, 200,
                "case {case:?}: an admitted origin type must be accepted by the update, got {} \
                 with {}",
                updated.status, updated.raw
            );
            version = updated.header("etag").to_string();
            let read = get_control(&router, &id).await;
            assert_eq!(
                read.root().find_text("OriginAccessControlOriginType"),
                Some(*moved_to),
                "case {case:?}: expected the stored origin type to be reported back, got {}",
                read.raw
            );
        }
    }
}

// =============================================================================
// 3. A value outside the set is refused stating the whole set
// =============================================================================

/// The forms a value outside the set takes, each built from a value the set DOES admit so the
/// rows come from the value set itself rather than from a literal.
fn inadmissible(admitted: &str) -> Vec<(String, String)> {
    vec![
        (
            "an admitted value miscased".to_string(),
            admitted.to_uppercase(),
        ),
        (
            "a name no origin type carries".to_string(),
            format!("{admitted}-bogus"),
        ),
        (
            "an admitted value with trailing text".to_string(),
            format!("{admitted}X"),
        ),
        ("the empty value".to_string(), String::new()),
    ]
}

/// The sentence this service refuses one inadmissible value with: the template's fixed text,
/// the value and member the request carried, and the whole value set.
fn expected_message(value: &str) -> String {
    format!(
        "1 validation error detected: Value '{value}' at '{MEMBER_PATH}' failed to satisfy \
         constraint: Member must satisfy enum value set: [{STATED_SET}]"
    )
}

/// The values a refusal states its enum value set over; empty for a message stating no set.
fn stated_values(message: &str) -> Vec<String> {
    let Some((_, set)) = message.split_once("enum value set: [") else {
        return Vec::new();
    };
    let Some((set, _)) = set.split_once(']') else {
        return Vec::new();
    };
    set.split(", ").map(str::to_string).collect()
}

/// Assert `answered` is the refusal the rule states for `value`.
fn assert_refused(answered: &Answer, case: &str, value: &str) {
    assert_eq!(
        answered.status, 400,
        "case {case:?}: expected HTTP 400 for a value outside the set, got {} with {}",
        answered.status, answered.raw
    );
    assert_eq!(
        answered.error_code(),
        MALFORMED_XML,
        "case {case:?}: expected {MALFORMED_XML}, got {:?} in {}",
        answered.error_code(),
        answered.raw
    );
    let actual = answered
        .root()
        .find_text("Message")
        .unwrap_or_default()
        .to_string();
    let expected = expected_message(value);
    assert_eq!(
        actual, expected,
        "case {case:?}: expected the message {expected:?}, got {actual:?}"
    );
    // The set the sentence STATES is the set the service admits, whatever order it lists them
    // in: every value it names is admitted and every admitted value is named.
    let mut stated = stated_values(&actual);
    stated.sort_unstable();
    let mut admitted: Vec<String> = ADMITTED_ORIGIN_ACCESS_CONTROL_ORIGIN_TYPES
        .iter()
        .map(|value| (*value).to_string())
        .collect();
    admitted.sort_unstable();
    assert_eq!(
        stated, admitted,
        "case {case:?}: the sentence must state every admitted origin type, got {stated:?}"
    );
}

#[tokio::test]
async fn a_value_outside_the_set_is_refused_by_the_create_stating_every_value_in_it() {
    let router = emulator();

    for admitted in ADMITTED_ORIGIN_ACCESS_CONTROL_ORIGIN_TYPES {
        for (form, value) in inadmissible(admitted) {
            let case = format!("a create carrying {form} of {admitted}");
            let answered =
                create_control(&router, &config_xml("oac-refused-create", &value)).await;
            assert_refused(&answered, &case, &value);
        }
    }
}

#[tokio::test]
async fn a_value_outside_the_set_is_refused_by_the_update_stating_every_value_in_it() {
    let router = emulator();

    // One stored control the updates are made against, created under an admitted origin type.
    let created = create_control(&router, &config_xml("oac-refused-update", "s3")).await;
    assert_eq!(
        created.status, 201,
        "case \"the stored control\": expected HTTP 201 from the create, got {} with {}",
        created.status, created.raw
    );
    let id = created.root().text_at("Id").unwrap_or_default().to_string();
    let etag = created.header("etag").to_string();

    for admitted in ADMITTED_ORIGIN_ACCESS_CONTROL_ORIGIN_TYPES {
        for (form, value) in inadmissible(admitted) {
            let case = format!("an update carrying {form} of {admitted}");
            let answered = update_control(
                &router,
                &id,
                &config_xml("oac-refused-update", &value),
                &etag,
            )
            .await;
            assert_refused(&answered, &case, &value);

            // The refused update changed nothing a later caller sees: the control still
            // carries the origin type it was created with, at the version the create minted.
            let read = get_control(&router, &id).await;
            assert_eq!(
                (
                    read.root().find_text("OriginAccessControlOriginType"),
                    read.header("etag")
                ),
                (Some("s3"), etag.as_str()),
                "case {case:?}: expected the refused update to leave the control untouched, got \
                 {}",
                read.raw
            );
        }
    }
}
