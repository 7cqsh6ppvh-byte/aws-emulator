// SPDX-License-Identifier: CC0-1.0

//! The modelled bound a `Retrieve` filter's own lists are held to, driven end-to-end over the
//! router the production emulator mounts.
//!
//! RULE: a `RetrievalFilterList` — the list a filter's `andAll` or `orAll` holds — carrying
//! fewer filters than the `@length` the model states for it (`min 2`,
//! `smithy_query(query="shape",shape="RetrievalFilterList")`) is refused, at ANY depth of the
//! filter tree and before any resource the request names is resolved, with the modelled
//! `ValidationException` (HTTP 400) carrying AWS's constraint-violation sentence: the
//! violation count, the member path the request carried the list at, and the requirement it
//! broke. The clause states no value, because a list of filters has no scalar rendering to
//! quote. A filter tree whose every list is within that bound is SERVED, as is a filter that
//! holds no list at all.
//!
//! Why the handler has to state it: the constraint sits on a member of a UNION
//! (`RetrievalFilterConfiguration$andAll`/`$orAll`), and the generated member schemas of a
//! union carry no trait map, so no walk ahead of the handler reports it. The other two
//! configuration members whose bounds are stated the same way for the same reason —
//! `knowledgeSource.assistantAssociationIds` and `numberOfResults` — are asserted by
//! `tests/all/retrieval_and_message_input_constraints.rs`; this suite is the filter tree.
//!
//! The emulator, the fixture and the reply reader come from
//! [`crate::knowledge_source_retrieval`], the suite that owns this service's retrieval
//! fixture, so the rows that are SERVED retrieve out of real persisted state.

use serde_json::{json, Value};

use crate::knowledge_source_retrieval::{Emulator, Fixture, Reply, ABSENT_UUID};

/// The error code every operation of this model declares for input it will not accept
/// (`smithy_query(query="operation",operation="Retrieve")` lists `ValidationException` with
/// `httpError` 400).
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// The query every row carries: a term each document of the fixture holds, so a served row is
/// a retrieval that really ran rather than one that matched nothing.
const QUERY: &str = "customer";

/// The `@length` minimum the model states on `RetrievalFilterList`, written out here rather
/// than imported from the implementation so the assertions pin the number the model publishes.
const FILTER_LIST_MIN: usize = 2;

/// The member paths the clauses are stated at. The nested ones are spelled as the framework's
/// own walk spells a member inside a list: the list, the element's 1-based position, the
/// collection step, then the member.
const PATH_AND_ALL: &str = "retrievalConfiguration.filter.andAll";
const PATH_OR_ALL: &str = "retrievalConfiguration.filter.orAll";
const PATH_OR_ALL_IN_AND_ALL: &str = "retrievalConfiguration.filter.andAll.2.member.orAll";
const PATH_OR_ALL_TWO_DEEP: &str =
    "retrievalConfiguration.filter.andAll.2.member.andAll.2.member.orAll";

/// AWS's envelope and clause for one violation whose value there is no rendering of to quote.
fn one_valueless_violation(member: &str, requirement: &str) -> String {
    format!(
        "1 validation error detected: Value at '{member}' failed to satisfy constraint: \
         {requirement}"
    )
}

/// The requirement half for a collection under its `@length` minimum: the framework's own
/// words for that class.
fn length_at_least(bound: usize) -> String {
    format!("Member must have length greater than or equal to {bound}")
}

/// One comparison a filter tree is built out of: a filter that breaks nothing on its own, so a
/// row's refusal can only be about the list it sits in
/// (`smithy_query(query="shape",shape="FilterAttribute")`).
fn comparison(key: &str) -> Value {
    json!({ "equals": { "key": key, "value": "voice" } })
}

/// One row: the filter the request carries, and the message it must be refused with — or
/// `None` for a filter that must be SERVED.
struct Row {
    case: &'static str,
    filter: Value,
    refused: Option<String>,
}

/// The rows the rule is asserted over. They differ along what the rule generalises over: which
/// of the two list-valued union members holds the list, how far under the bound the list is
/// (one element, none), how deep in the tree it sits (at the top, one level down, two levels
/// down), the filter forms that hold no list, and lists at and above the bound.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "an andAll holding one filter",
            filter: json!({ "andAll": [comparison("channel")] }),
            refused: Some(one_valueless_violation(
                PATH_AND_ALL,
                &length_at_least(FILTER_LIST_MIN),
            )),
        },
        Row {
            case: "an andAll holding no filter at all",
            filter: json!({ "andAll": [] }),
            refused: Some(one_valueless_violation(
                PATH_AND_ALL,
                &length_at_least(FILTER_LIST_MIN),
            )),
        },
        Row {
            case: "an orAll holding one filter",
            filter: json!({ "orAll": [comparison("channel")] }),
            refused: Some(one_valueless_violation(
                PATH_OR_ALL,
                &length_at_least(FILTER_LIST_MIN),
            )),
        },
        Row {
            case: "an orAll holding one filter, nested in an andAll that holds two",
            filter: json!({
                "andAll": [
                    comparison("channel"),
                    { "orAll": [comparison("locale")] },
                ]
            }),
            refused: Some(one_valueless_violation(
                PATH_OR_ALL_IN_AND_ALL,
                &length_at_least(FILTER_LIST_MIN),
            )),
        },
        Row {
            case: "an orAll holding one filter, two levels down the tree",
            filter: json!({
                "andAll": [
                    comparison("channel"),
                    {
                        "andAll": [
                            comparison("locale"),
                            { "orAll": [comparison("revision")] },
                        ]
                    },
                ]
            }),
            refused: Some(one_valueless_violation(
                PATH_OR_ALL_TWO_DEEP,
                &length_at_least(FILTER_LIST_MIN),
            )),
        },
        Row {
            case: "an andAll holding exactly as many filters as the bound admits",
            filter: json!({ "andAll": [comparison("channel"), comparison("locale")] }),
            refused: None,
        },
        Row {
            case: "an orAll holding more filters than the bound admits",
            filter: json!({
                "orAll": [
                    comparison("channel"),
                    comparison("locale"),
                    comparison("revision"),
                ]
            }),
            refused: None,
        },
        Row {
            case: "an andAll of two holding an orAll of two",
            filter: json!({
                "andAll": [
                    comparison("channel"),
                    { "orAll": [comparison("locale"), comparison("revision")] },
                ]
            }),
            refused: None,
        },
        Row {
            case: "a filter that is one comparison, holding no list",
            filter: comparison("channel"),
            refused: None,
        },
        Row {
            case: "a filter that is one prefix match, holding no list",
            filter: json!({ "startsWith": { "key": "locale", "value": "en" } }),
            refused: None,
        },
    ]
}

/// RULE: a filter list under the modelled minimum is refused with the modelled
/// `ValidationException` and AWS's constraint-violation message, wherever in the tree it sits,
/// and a tree whose every list is within the bound is served.
#[tokio::test]
async fn a_filter_list_is_held_to_the_length_the_model_states() {
    let emulator = Emulator::new();
    let fixture = Fixture::new(&emulator).await;

    for row in rows() {
        let case = row.case;
        let reply = retrieve(
            &emulator,
            &fixture.assistant_id,
            &json!({
                "knowledgeSource": { "assistantAssociationIds": [&fixture.support] },
                "filter": row.filter,
            }),
        )
        .await;
        match &row.refused {
            Some(expected) => {
                assert_eq!(
                    (reply.status, reply.error_type.as_str()),
                    (400, VALIDATION_EXCEPTION),
                    "case {case:?}: expected HTTP 400 {VALIDATION_EXCEPTION}, got {} {:?} ({})",
                    reply.status,
                    reply.error_type,
                    reply.body
                );
                let message = reply.string("/message");
                assert_eq!(
                    &message, expected,
                    "case {case:?}: expected the constraint-violation message {expected:?}, \
                     got {message:?}"
                );
            }
            None => assert_eq!(
                reply.status, 200,
                "case {case:?}: expected HTTP 200, got {} with {}",
                reply.status, reply.body
            ),
        }
    }
}

/// RULE: the refusal precedes every resource lookup — a filter list under the bound is refused
/// the same way whatever the assistant the route addresses, while a configuration inside every
/// bound reaches that lookup and is answered about the resource instead.
#[tokio::test]
async fn the_filter_is_refused_before_the_assistant_is_resolved() {
    let emulator = Emulator::new();
    let fixture = Fixture::new(&emulator).await;

    let under_the_minimum = json!({ "andAll": [comparison("channel")] });
    let expected = one_valueless_violation(PATH_AND_ALL, &length_at_least(FILTER_LIST_MIN));

    for (case, assistant) in [
        (
            "the assistant this account holds",
            fixture.assistant_id.as_str(),
        ),
        ("an assistant this account holds none of", ABSENT_UUID),
    ] {
        let reply = retrieve(
            &emulator,
            assistant,
            &json!({
                "knowledgeSource": { "assistantAssociationIds": [&fixture.support] },
                "filter": under_the_minimum,
            }),
        )
        .await;
        assert_eq!(
            (reply.status, reply.error_type.as_str()),
            (400, VALIDATION_EXCEPTION),
            "case {case:?}: expected HTTP 400 {VALIDATION_EXCEPTION}, got {} {:?} ({})",
            reply.status,
            reply.error_type,
            reply.body
        );
        let message = reply.string("/message");
        assert_eq!(
            &message, &expected,
            "case {case:?}: expected the constraint-violation message {expected:?}, got \
             {message:?}"
        );
    }

    // ... and the same request with a filter inside the bound reaches the lookup, which
    // answers the missing assistant.
    let reply = retrieve(
        &emulator,
        ABSENT_UUID,
        &json!({
            "knowledgeSource": { "assistantAssociationIds": [&fixture.support] },
            "filter": { "andAll": [comparison("channel"), comparison("locale")] },
        }),
    )
    .await;
    assert_eq!(
        (reply.status, reply.error_type.as_str()),
        (404, "ResourceNotFoundException"),
        "case \"a filter inside the bound against an absent assistant\": expected HTTP 404 \
         ResourceNotFoundException, got {} {:?} ({})",
        reply.status,
        reply.error_type,
        reply.body
    );
}

/// `Retrieve` against one assistant label with `configuration` carried verbatim, so a row can
/// state a configuration no typed request builder would let it state.
async fn retrieve(emulator: &Emulator, assistant_id: &str, configuration: &Value) -> Reply {
    emulator
        .send(
            "POST",
            &format!("/assistants/{assistant_id}/retrieve"),
            Some(json!({
                "retrievalQuery": QUERY,
                "retrievalConfiguration": configuration,
            })),
        )
        .await
}
