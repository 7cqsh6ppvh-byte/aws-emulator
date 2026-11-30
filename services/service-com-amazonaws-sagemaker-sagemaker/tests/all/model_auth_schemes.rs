// SPDX-License-Identifier: CC0-1.0

//! The AUTHENTICATION the service's on-disk model declares, asserted against the model
//! file itself.
//!
//! A model refresh rewrites `smithy-model/com-amazonaws-sagemaker-sagemaker.json`
//! wholesale, and the wire-signing requirement of every operation is read off that file:
//! the service shape's auth scheme, and whatever an operation declares to override it. A
//! refresh that dropped the scheme, or marked an operation as needing no credentials,
//! would silently stop the emulator from requiring a signature on it.
//!
//! So this suite pins the set: the service's declared scheme, and the operations that
//! waive it (none of the 453 bound operations does). It reads the shipped model rather
//! than restating it, so a later refresh that changes the set fails here and is reviewed
//! deliberately instead of landing unnoticed.

use serde_json::Value;

/// The model as shipped. Read from the crate's own source tree, which is the file
/// `build.rs` renders the service from.
const MODEL_JSON: &str = include_str!("../../smithy-model/com-amazonaws-sagemaker-sagemaker.json");

/// The trait id of the signing scheme AWS services authenticate with, and the one
/// `smithy_query(query="service_info")` reports for this service (`authSchemes: [sigv4]`).
const SIGV4_TRAIT: &str = "aws.auth#sigv4";

/// The trait an operation carries to say a caller may reach it WITHOUT credentials, and
/// the trait that names an explicit scheme list — an empty list waives signing too.
const OPTIONAL_AUTH_TRAIT: &str = "smithy.api#optionalAuth";
const AUTH_TRAIT: &str = "smithy.api#auth";

/// The model's shape map.
fn shapes() -> serde_json::Map<String, Value> {
    let model: Value = serde_json::from_str(MODEL_JSON).expect("the shipped model is JSON");
    model["shapes"]
        .as_object()
        .expect("the model declares a shape map")
        .clone()
}

/// RULE: the service shape declares the sigv4 scheme, and names a non-empty scheme list
/// wherever it names one at all — so every request this emulator serves is one the
/// framework requires a signature for.
#[test]
fn the_service_shape_declares_its_signing_scheme() {
    let shapes = shapes();
    let services: Vec<(&String, &Value)> = shapes
        .iter()
        .filter(|(_, shape)| shape["type"] == "service")
        .collect();
    assert_eq!(
        services.len(),
        1,
        "case service-shape-count: expected exactly one service shape, got {:?}",
        services.iter().map(|(id, _)| id.as_str()).collect::<Vec<_>>()
    );

    let (id, service) = services[0];
    let traits = service["traits"]
        .as_object()
        .unwrap_or_else(|| panic!("case {id}: the service shape must carry traits"));
    assert!(
        traits.contains_key(SIGV4_TRAIT),
        "case {id}: the service must declare {SIGV4_TRAIT}, got the traits {:?}",
        traits.keys().collect::<Vec<_>>()
    );
    assert!(
        !traits.contains_key(OPTIONAL_AUTH_TRAIT),
        "case {id}: the service must not waive authentication, got the traits {:?}",
        traits.keys().collect::<Vec<_>>()
    );
    if let Some(auth) = traits.get(AUTH_TRAIT) {
        let schemes = auth
            .as_array()
            .unwrap_or_else(|| panic!("case {id}: {AUTH_TRAIT} is a list, got {auth}"));
        assert!(
            !schemes.is_empty(),
            "case {id}: an empty {AUTH_TRAIT} list would waive signing, got {auth}"
        );
    }
}

/// RULE: no operation of this service overrides the service's scheme with one that needs
/// no credentials — neither by carrying `@optionalAuth` nor by declaring an empty `@auth`
/// list. The set of waiving operations is pinned EMPTY, so a refresh that adds one is
/// reviewed rather than silently served unsigned.
#[test]
fn no_operation_waives_the_services_signing_scheme() {
    let shapes = shapes();
    let operations: Vec<(&String, &Value)> = shapes
        .iter()
        .filter(|(_, shape)| shape["type"] == "operation")
        .collect();
    assert!(
        !operations.is_empty(),
        "case operation-count: the model must declare operations to check"
    );

    let waiving: Vec<&str> = operations
        .iter()
        .filter(|(_, shape)| {
            let Some(traits) = shape.get("traits").and_then(Value::as_object) else {
                return false;
            };
            traits.contains_key(OPTIONAL_AUTH_TRAIT)
                || traits
                    .get(AUTH_TRAIT)
                    .and_then(Value::as_array)
                    .is_some_and(|schemes| schemes.is_empty())
        })
        .map(|(id, _)| id.as_str())
        .collect();
    assert!(
        waiving.is_empty(),
        "case waiving-operations: no operation may waive the service's signing scheme, \
         got {waiving:?}"
    );
}
