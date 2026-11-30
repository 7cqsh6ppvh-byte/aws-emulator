// SPDX-License-Identifier: CC0-1.0

//! The page size `ListFlowExecutions` (`GET /flows/{flowIdentifier}/executions`) accepts.
//!
//! THE RULE UNDER TEST: this listing serves a page size of its own, smaller than the `@range`
//! maximum the model publishes for `maxResults`, and a request asking for more than it serves
//! is REFUSED — HTTP 400 `ValidationException` stating the range clause a value past a maximum
//! earns, naming the maximum this listing accepts — rather than quietly answered with a
//! shorter page. The accepted values are served, the refusal changes nothing in the store, and
//! the member is what decides it, so the same value is refused whether or not the request
//! narrows the listing to one alias.
//!
//! The table spans what the rule generalises over: no `maxResults` at all, the published floor
//! of the member, a value inside the accepted range, the accepted ceiling itself, one past it,
//! the maximum the model publishes (past what the listing accepts), one past THAT maximum, and
//! one below the published floor — so each published bound and one value past it is covered,
//! and both the bound this listing enforces and the bound the model declares are exercised.

use serde_json::json;

use crate::agent_and_flow_invocations::{passthrough_definition, DRAFT_VERSION};
use crate::agent_memory::Emulator;
// The listing's URI and the accessor for its summaries have ONE owner in this crate, beside the
// suite that pins what the listing reports (`tests/all/flow_node_execution.rs`); this suite pins
// the page size it accepts and drives the same call through them.
use crate::flow_node_execution::summaries;

/// The largest `maxResults` this listing accepts, which is what a refusal past it names.
const ACCEPTED_CEILING: i32 = 50;

/// The bounds the MODEL publishes for the member
/// (`smithy_query(query="operation",operation="ListFlowExecutions")` -> `maxResults` has
/// `range {min: 1, max: 1000}`), which is the widest the wire admits and what a value outside
/// it is refused against.
const MODELLED_FLOOR: i32 = 1;
/// See [`MODELLED_FLOOR`].
const MODELLED_CEILING: i32 = 1000;

/// The executions started on the alias under test. Three is enough for the rule: it is more
/// than the smallest accepted page and fewer than every larger one, so a page bound either
/// cuts the listing or does not.
const STARTED: usize = 3;

/// What one row of the table expects of the listing.
#[derive(Debug)]
enum Expected {
    /// The listing is served, carrying this many summaries.
    Page(usize),
    /// The listing is refused, stating this sentence.
    Refused(String),
}

/// The sentence a `maxResults` of `requested` past a maximum of `maximum` is refused with.
fn above(requested: i32, maximum: i32) -> String {
    format!(
        "1 validation error detected: Value '{requested}' at 'maxResults' failed to satisfy \
         constraint: Member must have value less than or equal to {maximum}"
    )
}

/// The sentence a `maxResults` of `requested` below a minimum of `minimum` is refused with.
fn below(requested: i32, minimum: i32) -> String {
    format!(
        "1 validation error detected: Value '{requested}' at 'maxResults' failed to satisfy \
         constraint: Member must have value greater than or equal to {minimum}"
    )
}

/// Every row of the table: the case, the `maxResults` the request carries, and what the
/// listing owes it.
fn rows() -> Vec<(&'static str, Option<i32>, Expected)> {
    vec![
        ("no maxResults at all", None, Expected::Page(STARTED)),
        (
            "the floor the model publishes",
            Some(MODELLED_FLOOR),
            Expected::Page(MODELLED_FLOOR as usize),
        ),
        ("inside the accepted range", Some(2), Expected::Page(2)),
        (
            "the largest page size this listing accepts",
            Some(ACCEPTED_CEILING),
            Expected::Page(STARTED),
        ),
        (
            "one past the page size this listing accepts",
            Some(ACCEPTED_CEILING + 1),
            Expected::Refused(above(ACCEPTED_CEILING + 1, ACCEPTED_CEILING)),
        ),
        (
            "the ceiling the model publishes, past what the listing accepts",
            Some(MODELLED_CEILING),
            Expected::Refused(above(MODELLED_CEILING, ACCEPTED_CEILING)),
        ),
        (
            "one past the ceiling the model publishes",
            Some(MODELLED_CEILING + 1),
            Expected::Refused(above(MODELLED_CEILING + 1, MODELLED_CEILING)),
        ),
        (
            "one below the floor the model publishes",
            Some(MODELLED_FLOOR - 1),
            Expected::Refused(below(MODELLED_FLOOR - 1, MODELLED_FLOOR)),
        ),
    ]
}

/// RULE: a `maxResults` above the page size this listing accepts is refused with the range
/// clause naming that maximum, and every value the listing accepts is served.
#[tokio::test]
async fn a_page_size_past_the_accepted_maximum_is_refused() {
    let emulator = Emulator::new();
    let case = "the executions of one aliased flow";
    let (flow, _, alias, _) = emulator
        .executable_flow(case, "paged-flow", passthrough_definition())
        .await;
    for index in 0..STARTED {
        let name = format!("run-{index}");
        let reply = emulator
            .start_flow_execution(
                &flow,
                &alias,
                "FlowInput",
                json!({ "data": name.clone() }),
                Some(&name),
            )
            .await;
        assert_eq!(
            reply.status,
            200,
            "setup: the start of {name:?} must be served, got {} {}",
            reply.status,
            reply.json(case)
        );
    }

    for (row, requested, expected) in rows() {
        let query = match requested {
            Some(value) => format!("&maxResults={value}"),
            None => String::new(),
        };
        let listed = emulator
            .list_flow_executions(&flow, Some(&alias), &query)
            .await;
        match &expected {
            Expected::Page(size) => {
                let body = listed.json(row);
                assert_eq!(
                    (listed.status, summaries(row, &body).len()),
                    (200, *size),
                    "case {row:?}: maxResults={requested:?} must page at {size}, got {} {body}",
                    listed.status
                );
            }
            Expected::Refused(message) => {
                assert_eq!(
                    (
                        listed.status,
                        listed.error_code(row),
                        listed.message(row)
                    ),
                    (400, "ValidationException".to_string(), message.clone()),
                    "case {row:?}: maxResults={requested:?} is past the accepted page size and \
                     must be refused as such, got {} {}",
                    listed.status,
                    listed.json(row)
                );
            }
        }
    }

    // A refusal reports nothing and changes nothing: the executions the starts wrote are all
    // still listed afterwards, at the largest page size this listing accepts.
    let listed = emulator
        .list_flow_executions(&flow, Some(&alias), &format!("&maxResults={ACCEPTED_CEILING}"))
        .await;
    let body = listed.json(case);
    assert_eq!(
        (listed.status, summaries(case, &body).len()),
        (200, STARTED),
        "case {case:?}: every started execution must still be listed after the refusals, got {} \
         {body}",
        listed.status
    );
}

/// RULE: the page size is a requirement of the MEMBER, so the same value is refused and the
/// same value accepted whichever listing the request addresses — narrowed to one alias or over
/// every alias of the flow.
#[tokio::test]
async fn the_accepted_page_size_does_not_depend_on_the_alias_narrowing() {
    let emulator = Emulator::new();
    let case = "one flow over two aliases";
    let (flow, _, alias, _) = emulator
        .executable_flow(case, "narrowed-flow", passthrough_definition())
        .await;
    let (sibling, _) = emulator
        .create_named_flow_alias(case, &flow, "second-alias", DRAFT_VERSION)
        .await;
    for (on_alias, name) in [(&alias, "narrowed-run"), (&sibling, "sibling-run")] {
        let reply = emulator
            .start_flow_execution(&flow, on_alias, "FlowInput", json!({ "data": name }), Some(name))
            .await;
        assert_eq!(
            reply.status,
            200,
            "setup: the start of {name:?} must be served, got {} {}",
            reply.status,
            reply.json(case)
        );
    }

    // (case, the alias the listing narrows to, the summaries it owes when accepted)
    let narrowings: Vec<(&str, Option<&str>, usize)> = vec![
        ("narrowed to one alias", Some(alias.as_str()), 1),
        ("every alias of the flow", None, 2),
        ("narrowed to the sibling alias", Some(sibling.as_str()), 1),
    ];
    for (row, narrowing, served) in narrowings {
        let refused = emulator
            .list_flow_executions(
                &flow,
                narrowing,
                &format!("&maxResults={}", ACCEPTED_CEILING + 1),
            )
            .await;
        assert_eq!(
            (
                refused.status,
                refused.error_code(row),
                refused.message(row)
            ),
            (
                400,
                "ValidationException".to_string(),
                above(ACCEPTED_CEILING + 1, ACCEPTED_CEILING)
            ),
            "case {row:?}: the page size past the accepted maximum must be refused here too, \
             got {} {}",
            refused.status,
            refused.json(row)
        );
        let listed = emulator
            .list_flow_executions(&flow, narrowing, &format!("&maxResults={ACCEPTED_CEILING}"))
            .await;
        let body = listed.json(row);
        assert_eq!(
            (listed.status, summaries(row, &body).len()),
            (200, served),
            "case {row:?}: the accepted page size must be served here too, got {} {body}",
            listed.status
        );
    }
}
