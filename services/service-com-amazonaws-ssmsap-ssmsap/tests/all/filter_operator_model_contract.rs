// SPDX-License-Identifier: CC0-1.0

//! Which `FilterOperator` values each filtered listing of this service accepts, read off
//! the Smithy model the crate ships and driven over the wire.
//!
//! Every wire case goes through the real router (the harness
//! `tests/all/application_lifecycle.rs` owns), so the restJson1 routing, the boundary
//! constraint validation, the handler and the response serialization all run exactly as
//! they do in the emulator binary.
//!
//! RULE under test: the operators a filtered listing accepts are the ones its OWN
//! `Filters` member documents — the single `FilterOperator` that member names when it
//! names one, and otherwise every value the model's `FilterOperator` enum declares — and
//! likewise the names it accepts are the ones that member lists when it lists any. So one
//! listing refusing an operator another listing serves is a difference in what each
//! member documents, not a difference between the listings.
//!
//! The expectation of every row here is DERIVED from the model file in this crate
//! (`smithy-model/com-amazonaws-ssmsap-ssmsap.json`) rather than written out beside the
//! assertion, so the contract the handlers are checked against is the shipped model
//! itself: a member whose documentation changes moves the expectation with it instead of
//! leaving a hand-copied sentence to be trusted.
//!
//! The rows span what the rule generalises over: all four filtered listings
//! (`ListApplications`, `ListConfigurationCheckOperations`, `ListOperationEvents`,
//! `ListOperations`), every `Filter$Name` each one filters by, and every operator the
//! model's enum declares — accepted and refused alike.

use std::collections::BTreeSet;

use serde_json::Value;
use service_com_amazonaws_ssmsap_ssmsap::ops::types::FILTER_OPERATOR_VALUES;
use service_com_amazonaws_ssmsap_ssmsap::state::{
    CONFIGURATION_CHECK_FILTER_NAMES, FILTER_NAMES, OPERATION_EVENT_FILTER_NAMES,
    OPERATION_FILTER_NAMES,
};

use crate::application_lifecycle::Emulator;
use crate::filter_validation::{filter, listings};
use crate::validation_message_rendering::{message, VALIDATION_EXCEPTION};

/// The Smithy model this crate ships, the one its handlers are generated from and the
/// one `smithy_query` answers from. Resolved at compile time from the crate root, read
/// at run time, so no test depends on the working directory.
const MODEL_PATH: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/smithy-model/com-amazonaws-ssmsap-ssmsap.json"
);

/// The namespace every shape of this service is declared in.
const NAMESPACE: &str = "com.amazonaws.ssmsap";

/// The shipped model, parsed.
fn model() -> Value {
    let text = std::fs::read_to_string(MODEL_PATH)
        .unwrap_or_else(|error| panic!("the crate ships its model at {MODEL_PATH}: {error}"));
    serde_json::from_str(&text).expect("the shipped Smithy model is JSON")
}

/// The documentation the model carries for `<input_shape>$Filters`.
fn filters_documentation(model: &Value, input_shape: &str) -> String {
    let shape = format!("{NAMESPACE}#{input_shape}");
    model
        .get("shapes")
        .and_then(|shapes| shapes.get(&shape))
        .and_then(|input| input.get("members"))
        .and_then(|members| members.get("Filters"))
        .and_then(|filters| filters.get("traits"))
        .and_then(|traits| traits.get("smithy.api#documentation"))
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("{shape}$Filters must carry documentation in the model"))
        .to_string()
}

/// The terms a documentation string marks up as code — how the model spells out the
/// values a member admits.
fn coded_terms(documentation: &str) -> Vec<String> {
    documentation
        .split("<code>")
        .skip(1)
        .filter_map(|rest| rest.split("</code>").next())
        .map(str::to_string)
        .collect()
}

/// The operators one listing's `Filters` documentation leaves it: the `FilterOperator`
/// values that member names, or — when it names none — every value the enum declares.
fn documented_operators(documentation: &str) -> Vec<&'static str> {
    let terms = coded_terms(documentation);
    let named: Vec<&'static str> = FILTER_OPERATOR_VALUES
        .iter()
        .copied()
        .filter(|operator| terms.iter().any(|term| term == operator))
        .collect();
    if named.is_empty() {
        FILTER_OPERATOR_VALUES.to_vec()
    } else {
        named
    }
}

/// The filter NAMES one listing's `Filters` documentation lists: its coded terms that are
/// not operator values. Empty when the member lists none, which leaves the catalogue to
/// the attributes the listing reports.
fn documented_names(documentation: &str) -> BTreeSet<String> {
    coded_terms(documentation)
        .into_iter()
        .filter(|term| !FILTER_OPERATOR_VALUES.contains(&term.as_str()))
        .collect()
}

/// How a listing restricted to ONE operator words the refusal of another, as the shared
/// validation states it.
fn operator_refusal(documented: &[&str], operator: &str) -> String {
    format!(
        "Filter Operator must be {}, but was {operator}",
        documented.join(", ")
    )
}

/// RULE: the per-listing filter contract is the one its own `Filters` member documents —
/// so the crate's catalogue for a listing whose member lists names is exactly those
/// names, and a listing whose member lists none is left the whole modelled operator enum.
#[test]
fn each_listing_takes_the_filter_contract_its_own_model_member_documents() {
    let model = model();

    // (the input shape whose `Filters` member states the contract, the catalogue this
    // crate admits for that listing)
    let rows: [(&str, &[&str]); 4] = [
        ("ListApplicationsInput", FILTER_NAMES),
        (
            "ListConfigurationCheckOperationsInput",
            CONFIGURATION_CHECK_FILTER_NAMES,
        ),
        ("ListOperationEventsInput", OPERATION_EVENT_FILTER_NAMES),
        ("ListOperationsInput", OPERATION_FILTER_NAMES),
    ];

    let mut restricted: Vec<&str> = Vec::new();
    for (input_shape, catalogue) in rows {
        let documentation = filters_documentation(&model, input_shape);
        let names = documented_names(&documentation);
        let operators = documented_operators(&documentation);

        if names.is_empty() {
            // A member that lists no names states no operator either, so the listing is
            // left every operator the enum declares.
            assert_eq!(
                operators,
                FILTER_OPERATOR_VALUES.to_vec(),
                "case {input_shape:?}: a member documenting no filter names leaves the \
                 whole modelled enum, got {operators:?} from {documentation:?}"
            );
            continue;
        }

        restricted.push(input_shape);
        let admitted: BTreeSet<String> = catalogue.iter().map(|name| (*name).to_string()).collect();
        assert_eq!(
            admitted, names,
            "case {input_shape:?}: the crate must admit exactly the names its member \
             documents, got {admitted:?} against {names:?}"
        );
        assert_eq!(
            operators.len(),
            1,
            "case {input_shape:?}: a member that lists its filter names documents the \
             operator for them, got {operators:?} from {documentation:?}"
        );
    }

    // The rule is per member, and the members differ: at least one of this service's
    // listings is restricted, so the wire test below really does exercise both branches.
    assert!(
        !restricted.is_empty(),
        "at least one Filters member of this service documents its own filter contract, \
         got none"
    );
}

/// RULE: a filtered listing serves exactly the operators its own `Filters` member leaves
/// it, over every name it filters by, and refuses any other modelled operator as
/// `ValidationException` (HTTP 400) naming the operator that member documents — so an
/// operator one listing refuses is served by a listing whose member leaves it usable.
#[tokio::test]
async fn every_listing_serves_the_operators_its_model_member_leaves_it() {
    let model = model();
    let emulator = Emulator::new();

    let mut served = 0usize;
    let mut refused = 0usize;
    for listing in listings(&emulator).await {
        let documentation = filters_documentation(&model, &format!("{}Input", listing.label));
        let documented = documented_operators(&documentation);

        for operator in FILTER_OPERATOR_VALUES {
            for name in listing.names {
                let case = format!("{} {name} {operator}", listing.label);
                let reply = emulator
                    .send(listing.path, listing.body(vec![filter(name, operator)]))
                    .await;

                if documented.contains(operator) {
                    served += 1;
                    assert_eq!(
                        reply.status, 200,
                        "case {case:?}: its Filters member leaves {operator:?} usable, \
                         got {}: {:?}",
                        reply.status, reply.body
                    );
                } else {
                    refused += 1;
                    assert_eq!(
                        reply.status, 400,
                        "case {case:?}: its Filters member documents {documented:?}, got \
                         {}: {:?}",
                        reply.status, reply.body
                    );
                    assert_eq!(
                        reply.code(),
                        VALIDATION_EXCEPTION,
                        "case {case:?}: expected {VALIDATION_EXCEPTION}, got {reply:?}"
                    );
                    let actual = message(&reply);
                    let expected = operator_refusal(&documented, operator);
                    assert_eq!(
                        actual, expected,
                        "case {case:?}: expected {expected:?}, got {actual:?}"
                    );
                }
            }
        }
    }

    // Both branches of the rule were taken, so neither assertion above was vacuous.
    assert!(
        served > 0 && refused > 0,
        "the rows must cover both an operator a member leaves usable and one it does \
         not, got {served} served and {refused} refused"
    );
}
