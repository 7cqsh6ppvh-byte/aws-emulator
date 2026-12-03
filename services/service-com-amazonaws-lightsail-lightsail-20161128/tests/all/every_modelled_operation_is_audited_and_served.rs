// SPDX-License-Identifier: CC0-1.0

//! Every operation this service's model binds is SERVED by its audited routing table: the
//! request reaches that operation's handler, and the call is recorded.
//!
//! The rule under test: an operation the model declares is one this emulator answers for,
//! through the table every request is resolved from. `build.rs` discovers the handlers from
//! `src/ops/`, but what this service answers from is its own management-event routing table
//! (`src/service/management_events.rs`, which `src/service.rs` hands back as the service's
//! routing table), so an operation present in the model and in `src/ops/` and ABSENT from
//! that table is not routed at all — the router answers the protocol's
//! "no such operation" response — however complete its handler is, and the call it would
//! have served is recorded nowhere. A model refresh that adds operations is exactly when the
//! two can drift, and nothing else in this crate's suites would notice.
//!
//! So the subject here is the WIRING, not any operation's behaviour: every bound operation is
//! called, with an empty body, and the only thing asserted is that the answer is neither the
//! not-routed response nor the scaffold's not-implemented signal. What each one then makes of
//! an empty request — a refusal naming a required member, or a success — is its own suite's
//! business.

use serde_json::{json, Value};

use crate::instance_lifecycle::{error_code, Emulator};

/// This service's model, as the crate ships it: the one statement of which operations exist.
const MODEL: &str =
    include_str!("../../smithy-model/com-amazonaws-lightsail-lightsail-20161128.json");

/// The status the `awsJson1_1` protocol answers a request naming no operation this service
/// serves with — what a request for an operation missing from the audited table gets.
const NOT_ROUTED_STATUS: u16 = 404;

/// The wire error code the scaffold answers for an operation this emulator does not serve,
/// and the HTTP status that goes with it.
const NOT_IMPLEMENTED: (u16, &str) = (501, "NotImplemented");

/// Every operation the model's service shape binds, by the name the wire addresses it under.
fn modelled_operations() -> Vec<String> {
    let model: Value = serde_json::from_str(MODEL).expect("this service's model parses as JSON");
    let shapes = model["shapes"]
        .as_object()
        .expect("a Smithy model declares shapes")
        .clone();
    let mut bound: Vec<String> = shapes
        .values()
        .filter(|shape| shape["type"] == json!("service"))
        .flat_map(|service| service["operations"].as_array().cloned().unwrap_or_default())
        .filter_map(|operation| {
            operation["target"]
                .as_str()
                .and_then(|target| target.split('#').nth(1))
                .map(str::to_string)
        })
        .collect();
    bound.sort();
    bound.dedup();
    bound
}

/// RULE: every operation the model binds is routed to its own handler through the audited
/// table, so none answers the not-routed response or the not-implemented signal.
#[tokio::test]
async fn every_modelled_operation_reaches_its_handler_through_the_audited_table() {
    let operations = modelled_operations();
    assert!(
        operations.len() > 100,
        "the model must bind the operations this case walks, got {} of them",
        operations.len()
    );

    let emulator = Emulator::new();
    for operation in operations {
        // The emptiest request there is: an operation that models a required member refuses
        // it at the boundary, which is already past the routing this case is about.
        let (status, body) = emulator.call(&operation, json!({})).await;
        assert_ne!(
            status, NOT_ROUTED_STATUS,
            "case {operation:?}: the model binds this operation, so a request for it must \
             reach a handler rather than go unrouted; add its row to `audited_table` in \
             `src/service/management_events.rs`. Got HTTP {status} with {body:?}"
        );
        let (not_implemented_status, not_implemented_code) = NOT_IMPLEMENTED;
        assert_ne!(
            (status, error_code(&body).as_str()),
            (not_implemented_status, not_implemented_code),
            "case {operation:?}: every operation of this service is implemented, so none may \
             answer the scaffold's signal. Got HTTP {status} with {body:?}"
        );
    }
}
