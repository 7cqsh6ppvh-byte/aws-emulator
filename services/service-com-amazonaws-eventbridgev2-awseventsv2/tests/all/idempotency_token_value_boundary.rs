// SPDX-License-Identifier: CC0-1.0

//! Where the idempotency-token parameter being MISSING ends and its value being NOT VALID
//! begins, read where a client reads it: off the `rpcv2Cbor` wire.
//!
//! The rule under test: **a call of this service that is idempotent on a token requires a
//! usable value in that member wherever the request STATES it, and the request's own value
//! decides which refusal it earns. A request that states the member with a value of zero
//! length, which its `@length` starting at one cannot carry, states the parameter with nothing
//! in it, and that parameter is MISSING: `400` `InvalidInputException` whose whole `Message` is
//! `ClientToken is required`. A value that DOES carry characters is held to the member's own
//! constraints instead: inside them the call is served, outside them the value is NOT VALID
//! and keeps AWS's constraint envelope naming the member, quoting the value and stating the
//! requirement it broke. The member OMITTED states no parameter at all and is served, as a
//! call that is idempotent on nothing. Either refusal is decided from the request alone, so a
//! create that earns one mints nothing.**
//!
//! The member's constraints are the source of every row:
//! `smithy_query(query="shape", shape="ClientToken")` — `@idempotencyToken`, `@length` 1..64,
//! `@pattern` `^[\u0021-\u007E]+$` (the printable ASCII range, space and DEL excluded). The
//! rows walk that catalogue at each published bound and one past it: the length minimum and
//! one short of it, the length maximum and one past it, and the lowest and highest characters
//! the grammar admits beside the one just below and the one just above them.
//!
//! The rows span what the rule generalises over:
//!
//! * the member omitted, and every class of stated value;
//! * each published bound of the member's `@length` and of its `@pattern`'s character range,
//!   plus one past each, so no row sits only where the recorded case sat;
//! * more than one call that takes the member — the create of an event bus and the create of a
//!   subscriber ON a bus — so the boundary is keyed to the member and not to one operation
//!   (`crate::an_idempotency_token_is_required` spans the stated-empty half over every call
//!   that takes it, the rotation of a webhook credential included, and
//!   `crate::a_call_omitting_the_idempotency_token_is_served` the omitted half);
//! * and what each answer left behind: the resource of a served row is readable afterwards,
//!   the resource of a refused row was never minted.
//!
//! Nothing here waits on the wall clock: the one wait is for a bus to REPORT `ACTIVE`, polled
//! for that CONDITION under a generous deadline by the shared harness.

use engine::InMemoryEngine;
use smithy_server_runtime::Operation;

use service_com_amazonaws_eventbridgev2_awseventsv2 as eventsv2;

use eventsv2::ops::create_event_bus::CreateEventBus;
use eventsv2::ops::create_subscriber::CreateSubscriber;

use crate::modelled_input_refusal::{
    assert_refused, bus_names, clause, constraint_envelope, create_bus, create_subscriber, encoded,
    must_match, rendered, subscriber_names, Wire, CLIENT_TOKEN_MAX, CLIENT_TOKEN_PATTERN,
    CLIENT_TOKEN_REQUIRED, INVALID_INPUT_EXCEPTION,
};

/// The status both refusals are served on: `InvalidInputException`'s own `@httpError(400)`.
const INVALID_INPUT_STATUS: u16 = 400;

/// The dotted member path a constraint clause about the token names it by.
const CLIENT_TOKEN_PATH: &str = "clientToken";

/// The shortest value the member can carry: its `@length` minimum.
const CLIENT_TOKEN_MIN: usize = 1;

/// What one row expects of the answer.
#[derive(Debug, Clone)]
enum Answer {
    /// The call is served: the value sits inside every constraint the member declares.
    Served,
    /// The parameter is MISSING: the one wording of that refusal, naming the member.
    Missing,
    /// The value is NOT VALID: AWS's constraint envelope over this one clause.
    NotValid(String),
}

/// One row: how the request states the token, the value it states, and the answer that value
/// earns.
#[derive(Debug, Clone)]
struct Row {
    case: &'static str,
    token: Option<String>,
    answer: Answer,
}

/// Every row of the catalogue, built from the member's own constraints.
fn rows() -> Vec<Row> {
    let shortest = "x".repeat(CLIENT_TOKEN_MIN);
    let longest = "t".repeat(CLIENT_TOKEN_MAX);
    let past_longest = "t".repeat(CLIENT_TOKEN_MAX + 1);
    let grammar = must_match(CLIENT_TOKEN_PATTERN);
    vec![
        Row {
            // The member the model tags `@idempotencyToken` rather than `@required`: a call
            // that states it not at all asks for no idempotency, which this service grants.
            case: "the member omitted",
            token: None,
            answer: Answer::Served,
        },
        Row {
            case: "a value one character short of the length minimum",
            token: Some(String::new()),
            answer: Answer::Missing,
        },
        Row {
            case: "a value of exactly the length minimum",
            token: Some(shortest),
            answer: Answer::Served,
        },
        Row {
            case: "a value of exactly the length maximum",
            token: Some(longest),
            answer: Answer::Served,
        },
        Row {
            case: "a value one character past the length maximum",
            token: Some(past_longest.clone()),
            answer: Answer::NotValid(clause(
                &past_longest,
                CLIENT_TOKEN_PATH,
                &format!("Member must have length less than or equal to {CLIENT_TOKEN_MAX}"),
            )),
        },
        Row {
            // The two ends of the grammar's character range: `!` is U+0021 and `~` is
            // U+007E.
            case: "the lowest and the highest character the grammar admits",
            token: Some("!~".to_string()),
            answer: Answer::Served,
        },
        Row {
            // U+0020, one below the range's lower end.
            case: "a character one below the grammar's range",
            token: Some(" ".to_string()),
            answer: Answer::NotValid(clause(" ", CLIENT_TOKEN_PATH, &grammar)),
        },
        Row {
            // U+007F, one above the range's upper end.
            case: "a character one above the grammar's range",
            token: Some("\u{7f}".to_string()),
            answer: Answer::NotValid(clause("\u{7f}", CLIENT_TOKEN_PATH, &grammar)),
        },
    ]
}

/// The name the row at `index` gives the resource it creates, so a served row collides with
/// nothing another row minted.
fn resource_name(prefix: &str, index: usize) -> String {
    format!("{prefix}-{index}")
}

/// Assert the answer to one row, and hand back whether the call was served.
fn assert_answer(case: &str, status: u16, body: &[u8], answer: &Answer) -> bool {
    match answer {
        Answer::Served => {
            assert_eq!(
                status,
                200,
                "case {case:?}: a value inside every constraint the member declares must be \
                 served, got {status} with {:?}",
                rendered(body)
            );
            true
        }
        Answer::Missing => {
            assert_refused(
                case,
                status,
                body,
                INVALID_INPUT_STATUS,
                INVALID_INPUT_EXCEPTION,
                Some(CLIENT_TOKEN_REQUIRED),
            );
            false
        }
        Answer::NotValid(clause) => {
            assert_refused(
                case,
                status,
                body,
                INVALID_INPUT_STATUS,
                INVALID_INPUT_EXCEPTION,
                Some(&constraint_envelope(std::slice::from_ref(clause))),
            );
            false
        }
    }
}

// ---------------------------------------------------------------------------
// The boundary, on the create of an event bus
// ---------------------------------------------------------------------------

/// Every row of the catalogue against `CreateEventBus`, and what each answer left in the
/// store: a served row's bus is listed afterwards, a refused row's bus was never minted.
#[tokio::test]
async fn the_value_decides_which_refusal_a_bus_create_earns() {
    let wire = Wire::new();
    let mut served: Vec<String> = Vec::new();
    let mut refused: Vec<String> = Vec::new();

    for (index, row) in rows().into_iter().enumerate() {
        let name = resource_name("token-boundary-bus", index);
        let (status, body) = wire
            .send(
                CreateEventBus::<InMemoryEngine>::NAME,
                encoded::<CreateEventBus<InMemoryEngine>>(&create_bus(&name, row.token.as_deref())),
            )
            .await;
        if assert_answer(row.case, status, &body, &row.answer) {
            served.push(name);
        } else {
            refused.push(name);
        }
    }

    let case = "what the rows left behind";
    let held = bus_names(&wire, case).await;
    for name in &served {
        assert!(
            held.contains(name),
            "case {case:?}: the served create of {name:?} must mint its bus, got {held:?}"
        );
    }
    for name in &refused {
        assert!(
            !held.contains(name),
            "case {case:?}: the refused create of {name:?} must mint no bus, got {held:?}"
        );
    }
    assert!(
        !served.is_empty() && !refused.is_empty(),
        "case {case:?}: the catalogue must hold both served and refused rows, got \
         {served:?} / {refused:?}"
    );
}

// ---------------------------------------------------------------------------
// The same boundary, on a create of a resource ON a bus
// ---------------------------------------------------------------------------

/// The same catalogue against `CreateSubscriber`, so the boundary belongs to the member rather
/// than to one operation — and the subscribers a refused row named are not on the bus
/// afterwards.
#[tokio::test]
async fn the_value_decides_which_refusal_a_subscriber_create_earns() {
    let wire = Wire::new();
    let bus = wire
        .active_bus("the bus the rows create onto", "token-boundary-host-bus")
        .await;
    let mut served: Vec<String> = Vec::new();
    let mut refused: Vec<String> = Vec::new();

    for (index, row) in rows().into_iter().enumerate() {
        let name = resource_name("token-boundary-subscriber", index);
        let (status, body) = wire
            .send(
                CreateSubscriber::<InMemoryEngine>::NAME,
                encoded::<CreateSubscriber<InMemoryEngine>>(&create_subscriber(
                    &name,
                    &bus,
                    row.token.as_deref(),
                )),
            )
            .await;
        if assert_answer(row.case, status, &body, &row.answer) {
            served.push(name);
        } else {
            refused.push(name);
        }
    }

    let case = "what the rows left on the bus";
    let held = subscriber_names(&wire, case, &bus).await;
    for name in &served {
        assert!(
            held.contains(name),
            "case {case:?}: the served create of {name:?} must mint its subscriber, got {held:?}"
        );
    }
    for name in &refused {
        assert!(
            !held.contains(name),
            "case {case:?}: the refused create of {name:?} must mint no subscriber, got {held:?}"
        );
    }
}
