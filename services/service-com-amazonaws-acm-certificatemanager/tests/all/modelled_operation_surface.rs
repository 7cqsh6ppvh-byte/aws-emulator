// SPDX-License-Identifier: CC0-1.0

//! Every operation this service's model binds is reachable on the wire
//! (`POST /`, `X-Amz-Target: CertificateManager.<Op>`, awsJson1_1).
//!
//! The rule under test: a request naming an operation the model binds to this service
//! is answered by that operation's own handler — its implemented contract, or the
//! scaffold's "not written yet" 501 while it is still a stub — and never by the
//! framework's routing refusal, which is the answer reserved for an operation this
//! emulator does not serve at all. An operation whose input or output types the stub
//! generator declines to render is no exception: a declined operation is hand-authored,
//! and hand-authored is not less served.
//!
//! The table is the model's OWN operation list, parsed out of the snapshot this crate
//! is generated from, so it spans the whole surface rather than the operations that
//! happened to exist when this suite was written: every operation a model refresh adds
//! becomes a row, and nothing has to be restated here. The two refusals are told apart
//! by their wording, so the negative rows below — names the model binds nothing for —
//! pin that the positive rows cannot pass vacuously.
//!
//! The last test is the round trip for the one operation whose types are hand-authored
//! (`GetAccountConfiguration`, declined for its `smithy.api#Unit` input): what it
//! reports is what `PutAccountConfiguration` persisted, which no stub and no default
//! can answer for it.

use std::sync::LazyLock;

use serde_json::{json, Value};

use crate::certificate_lifecycle::{call, error_message, router};

/// The model snapshot this crate is generated from, embedded at compile time: the
/// operation table below is read off it, so the suite asks the model what the surface
/// is instead of carrying a copy of the answer.
const MODEL: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/smithy-model/com-amazonaws-acm-certificatemanager.json"
));

/// Operation names the model binds nothing for: a name with a plural, a misspelling,
/// a miscased name, the snake-cased spelling of a real one, and a name from another
/// service's surface. Each must draw the routing refusal — which is what makes the
/// discriminator in [`served`] a real one.
const UNBOUND_OPERATION_NAMES: &[&str] = &[
    "GetAccountConfigurations",
    "DescribeCertificates",
    "getaccountconfiguration",
    "get_account_configuration",
    "ListBuckets",
];

/// Every operation the model BINDS to this service, parsed once for the whole suite.
static MODELLED_OPERATIONS: LazyLock<Vec<String>> = LazyLock::new(parse_modelled_operations);

/// Every operation the model BINDS to this service, sorted and deduplicated.
///
/// Read off the service shape's own `operations` list — the same binding
/// `smithy_query(query="list_operations")` reports — because an operation shape the
/// service does not bind is not routable and is not this suite's business. This model
/// declares no `resource` shapes, so the service shape is the only binding site; a
/// refresh that introduced one would show up as a row this list is missing.
fn parse_modelled_operations() -> Vec<String> {
    let model: Value = serde_json::from_str(MODEL).expect("the model snapshot parses as JSON");
    let shapes = model["shapes"]
        .as_object()
        .expect("the model snapshot declares shapes");

    let mut bound: Vec<String> = Vec::new();
    for (id, shape) in shapes {
        if shape["type"] != json!("service") {
            continue;
        }
        let operations = shape["operations"]
            .as_array()
            .unwrap_or_else(|| panic!("the service shape {id} binds operations"));
        for operation in operations {
            let target = operation["target"]
                .as_str()
                .unwrap_or_else(|| panic!("case {id}: a bound operation names a target"));
            let name = target.split('#').next_back().unwrap_or(target);
            bound.push(name.to_string());
        }
    }
    bound.sort();
    bound.dedup();
    bound
}

/// Whether the answer came from the operation's own handler.
///
/// Both refusals are a 501, and the wording is what separates them: the scaffold says
/// an operation is scaffolded but not implemented, while the framework's routing
/// refusal — the answer for an operation this emulator does not serve — says only that
/// it is not implemented. A status below 500 is a handler's own answer, success and
/// modelled client failure alike; every OTHER 5xx is a framework fault surfacing
/// before or around the handler, so it does not count as the operation having been
/// served either.
fn served(status: u16, body: &Value) -> bool {
    status < 500 || (status == 501 && error_message(body).contains("scaffolded"))
}

/// RULE: every operation the model binds is answered by a handler of its own.
///
/// Each row posts an empty body, so what it asserts is DISPATCH and nothing else: an
/// operation with a required member answers the modelled 400 its own input schema
/// produces, which is as much its own answer as a 200 or the scaffold's 501 is. What
/// each operation then DOES is the business of that operation's own suite.
#[tokio::test]
async fn every_modelled_operation_is_answered_by_its_own_handler() {
    let operations = &*MODELLED_OPERATIONS;
    assert!(
        operations.len() > 1,
        "case model: the model must bind operations for this suite to assert anything, got \
         {operations:?}"
    );
    assert!(
        operations.iter().any(|name| name == "GetAccountConfiguration"),
        "case model: the operation whose types are hand-authored must be among the bound \
         operations, got {operations:?}"
    );

    for operation in operations {
        // A fresh store per row: no row may be answered out of what another wrote.
        let router = router();
        let (status, body) = call(&router, operation, &json!({})).await;
        assert!(
            served(status, &body),
            "case {operation}: a modelled operation must be answered by its own handler, got \
             {status} {body:?}"
        );
    }
}

/// RULE: the routing refusal is for an operation the model binds nothing for — so the
/// answer the test above rejects is an answer this emulator really does give.
#[tokio::test]
async fn an_operation_the_model_does_not_bind_draws_the_routing_refusal() {
    let bound = &*MODELLED_OPERATIONS;

    for operation in UNBOUND_OPERATION_NAMES {
        assert!(
            !bound.iter().any(|name| name == operation),
            "case {operation}: this row is only meaningful while the model binds no such \
             operation, got {bound:?}"
        );

        let router = router();
        let (status, body) = call(&router, operation, &json!({})).await;
        assert_eq!(
            status, 501,
            "case {operation}: an operation the model does not bind must be refused with 501, \
             got {status} {body:?}"
        );
        assert!(
            !served(status, &body),
            "case {operation}: the refusal must be the framework's routing refusal, got \
             {status} {body:?}"
        );
    }
}

/// RULE: the operation whose types are hand-authored serves its read — it reports the
/// configuration the write persisted, over both directions of its own wire shapes.
///
/// The overlap with `account_configuration.rs` is deliberate and the two ask different
/// questions: that suite is about the configuration's SEMANTICS (the default, the
/// accepted range, idempotency, what a refused write leaves), while this one is about
/// the hand-authored `smithy.api#Unit` input and output shapes still being declared
/// and wired — a request this operation can deserialize and an answer it can
/// serialize. A model refresh breaks the second without touching the first, so the
/// rows stay here rather than being folded into that suite.
#[tokio::test]
async fn the_hand_authored_operation_reports_what_the_write_persisted() {
    // The published bounds of `ExpiryEventsConfiguration$DaysBeforeExpiry` as ACM
    // accepts them, and a value between them
    // (`smithy_query(query="shape", shape="com.amazonaws.acm#ExpiryEventsConfiguration")`).
    for days in [1, 23, 45] {
        let router = router();
        let (status, response) = call(
            &router,
            "PutAccountConfiguration",
            &json!({
                "ExpiryEvents": { "DaysBeforeExpiry": days },
                "IdempotencyToken": format!("surface{days}"),
            }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {days}: PutAccountConfiguration must succeed, got {status} {response:?}"
        );

        let (status, body) = call(&router, "GetAccountConfiguration", &json!({})).await;
        assert_eq!(
            status, 200,
            "case {days}: GetAccountConfiguration must answer 200, got {status} {body:?}"
        );
        assert_eq!(
            body["ExpiryEvents"]["DaysBeforeExpiry"],
            json!(days),
            "case {days}: the read must report the persisted DaysBeforeExpiry, got {body:?}"
        );
    }
}
