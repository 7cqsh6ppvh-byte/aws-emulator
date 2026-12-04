// SPDX-License-Identifier: CC0-1.0

//! What a create of a resource ON an event bus answers when the request carries no value in
//! the member it is idempotent on — read where a client reads it: off the `rpcv2Cbor` wire.
//!
//! The rule under test: **a create of a resource ON an event bus (an EventSource, a
//! subscriber) REQUIRES the parameter it is idempotent on: a request carrying no value in
//! `ClientToken` — the member omitted, or stated with a value of zero length — is refused
//! `400` `InvalidInputException` whose whole `Message` is `ClientToken is required`, decided
//! from the REQUEST alone and so answered before the event bus the request names is resolved,
//! and the refused create mints nothing.**
//!
//! `smithy_query(query="operation", operation="CreateEventSource,CreateSubscriber")`: each
//! takes `EventBusArn` `@required`, declares `ClientToken` as `@idempotencyToken` with
//! `@length` 1..64 and `@pattern` `^[\u0021-\u007E]+$` (not `@required`, which is why a
//! code-generated client fills it in), and models BOTH `InvalidInputException` ("A request
//! parameter is missing or not valid.", `@httpError` 400) and `ResourceNotFoundException`
//! (`@httpError` 404) — so which of the two a request wrong in both ways is answered in is
//! the ordering this suite pins. The refusal names the member and nothing else: no value of
//! the request and nothing of this service's state is interpolated into it.
//!
//! The rows span what the rule generalises over:
//!
//! * both creates of a resource on a bus, so the rule is keyed to neither one;
//! * both ways a request carries no value in the member — omitting it, and stating it with a
//!   value of zero length;
//! * whether the bus the request names is there or not: either way the refusal is for the
//!   TOKEN, which is what says it is decided before the bus is resolved;
//! * the complement on the same requests with a usable token: served on a bus that is there
//!   (and the resource read back through its own Describe), refused `404` about the BUS on one
//!   that is not — so the `400` wins only while the parameter fault is present;
//! * and the create of the BUS itself, omitting the member, which is SERVED: the requirement
//!   reaches the creates of a resource on a bus, and the bus create reads the member for
//!   replay alone (`crate::an_idempotency_token_is_required` spans the readings every call
//!   that takes the member shares).
//!
//! Nothing here waits on the wall clock: the one wait is for a bus to REPORT `ACTIVE`, polled
//! for that CONDITION under a generous deadline by the shared harness.

use engine::InMemoryEngine;
use smithy_server_runtime::Operation;

use service_com_amazonaws_eventbridgev2_awseventsv2 as eventsv2;

use eventsv2::ops::create_event_bus::CreateEventBus;
use eventsv2::ops::create_event_source::CreateEventSource;
use eventsv2::ops::create_subscriber::CreateSubscriber;
use eventsv2::ops::describe_event_bus::DescribeEventBus;
use eventsv2::ops::describe_event_source::DescribeEventSource;
use eventsv2::ops::describe_subscriber::DescribeSubscriber;
use eventsv2::ops::list_event_sources::ListEventSources;
use eventsv2::ops::list_subscribers::ListSubscribers;
use eventsv2::ops::types::{
    DescribeEventBusInput, DescribeEventSourceInput, DescribeSubscriberInput,
    ListEventSourcesInput, ListSubscribersInput,
};

use crate::modelled_input_refusal::{
    create_bus, create_source, create_subscriber, encoded, refusal, rendered, unminted_arn, Wire,
    INVALID_INPUT_EXCEPTION, REGION, RESOURCE_NOT_FOUND_EXCEPTION,
};

/// The whole `Message` of the refusal: the fixed text of the missing-parameter class, whose
/// one variable part is the member name the model declares.
const CLIENT_TOKEN_REQUIRED: &str = "ClientToken is required";

/// The member that refusal names, as the model spells it.
/// Source: `smithy_query(query="shape", shape="CreateSubscriberRequest")`.
const CLIENT_TOKEN_MEMBER: &str = "ClientToken";

/// The status the refusal is served on: `InvalidInputException`'s own `@httpError(400)`.
const INVALID_INPUT_STATUS: u16 = 400;

/// The status the not-found answer is served on: `ResourceNotFoundException`'s own
/// `@httpError(404)`.
const RESOURCE_NOT_FOUND_STATUS: u16 = 404;

/// A page size inside `MaxResults`' modelled `@range` that holds everything a case creates.
const WHOLE_PAGE: i32 = 50;

/// The ways a request carries NO value in the member: the member omitted, and the member
/// stated with a value of zero length — `ClientToken`'s own `@length` starts at one, so that
/// is no value it could carry.
/// Source: `smithy_query(query="shape", shape="ClientToken")`.
const CARRIES_NO_TOKEN: [(&str, Option<&str>); 2] = [
    ("omitting the member", None),
    ("stating the member empty", Some("")),
];

/// Assert `status` and the body are this service's refusal of a create that carries no value
/// in the member.
fn assert_token_required(case: &str, status: u16, body: &[u8]) {
    assert_eq!(
        status, INVALID_INPUT_STATUS,
        "case {case:?}: expected HTTP {INVALID_INPUT_STATUS}, got {status} with {:?}",
        rendered(body)
    );
    let (code, message) = refusal(case, body);
    assert_eq!(
        code, INVALID_INPUT_EXCEPTION,
        "case {case:?}: expected {INVALID_INPUT_EXCEPTION}, got {code:?} with {message:?}"
    );
    assert_eq!(
        message, CLIENT_TOKEN_REQUIRED,
        "case {case:?}: expected the whole Message {CLIENT_TOKEN_REQUIRED:?}, got {message:?}"
    );
}

/// The names of every event source on `bus`.
async fn source_names(wire: &Wire, case: &str, bus: &str) -> Vec<String> {
    wire.ok::<ListEventSources<InMemoryEngine>>(
        case,
        &ListEventSourcesInput {
            event_bus_arn: Some(bus.to_string()),
            max_results: WHOLE_PAGE,
            ..Default::default()
        },
    )
    .await
    .event_sources
    .unwrap_or_default()
    .into_iter()
    .filter_map(|held| held.name)
    .collect()
}

/// The names of every subscriber on `bus`.
async fn subscriber_names(wire: &Wire, case: &str, bus: &str) -> Vec<String> {
    wire.ok::<ListSubscribers<InMemoryEngine>>(
        case,
        &ListSubscribersInput {
            event_bus_arn: Some(bus.to_string()),
            max_results: WHOLE_PAGE,
            ..Default::default()
        },
    )
    .await
    .subscribers
    .unwrap_or_default()
    .into_iter()
    .filter_map(|held| held.name)
    .collect()
}

/// The rule itself: every create of a resource on a bus that carries no value in the member is
/// refused for that parameter — whichever create it is, whichever way it carries none, and
/// whether or not the bus it names is there — and every refused create mints nothing.
#[tokio::test]
async fn a_create_on_a_bus_carrying_no_token_is_refused_for_the_parameter() {
    let wire = Wire::new();
    let live = wire
        .active_bus("the bus the creates address", "token-required-bus")
        .await;
    let absent = unminted_arn(REGION, "no-such-bus", "zzzzzzzzzzzzzzzzzzzzzzzzz");

    for (how, token) in CARRIES_NO_TOKEN {
        for (where_it_points, bus) in [
            ("a bus that is there", live.as_str()),
            ("a bus that does not exist", absent.as_str()),
        ] {
            let suffix = format!("{how}-{where_it_points}").replace(' ', "-");
            // (case, operation, the request body)
            let rows: Vec<(String, &str, Vec<u8>)> = vec![
                (
                    format!("an event-source create {how}, on {where_it_points}"),
                    CreateEventSource::<InMemoryEngine>::NAME,
                    encoded::<CreateEventSource<InMemoryEngine>>(&create_source(
                        &format!("source-{suffix}"),
                        bus,
                        token,
                    )),
                ),
                (
                    format!("a subscriber create {how}, on {where_it_points}"),
                    CreateSubscriber::<InMemoryEngine>::NAME,
                    encoded::<CreateSubscriber<InMemoryEngine>>(&create_subscriber(
                        &format!("subscriber-{suffix}"),
                        bus,
                        token,
                    )),
                ),
            ];
            for (case, operation, body) in rows {
                let (status, body) = wire.send(operation, body).await;
                assert_token_required(&case, status, &body);
            }
        }
    }

    // Nothing any refused create named was written: the bus they addressed holds neither an
    // event source nor a subscriber.
    let case = "what the refused creates left behind";
    let sources = source_names(&wire, case, &live).await;
    assert!(
        sources.is_empty(),
        "case {case:?}: a create refused for the token must mint no event source, got {sources:?}"
    );
    let subscribers = subscriber_names(&wire, case, &live).await;
    assert!(
        subscribers.is_empty(),
        "case {case:?}: a create refused for the token must mint no subscriber, got \
         {subscribers:?}"
    );

    // And the member name the refusal states is the one the model declares, so the fixed text
    // and its one variable part cannot drift apart.
    assert_eq!(
        CLIENT_TOKEN_REQUIRED,
        format!("{CLIENT_TOKEN_MEMBER} is required"),
        "the refusal names the member the model declares"
    );
}

/// The ordering complement: the SAME creates stating a usable token are answered about the BUS
/// they name — `404` when it is not there — so the `400` above belongs to the parameter and
/// wins only while that fault is present.
#[tokio::test]
async fn a_create_stating_a_token_is_answered_about_the_bus_it_names() {
    let wire = Wire::new();
    let absent = unminted_arn(REGION, "no-such-bus", "zzzzzzzzzzzzzzzzzzzzzzzzz");

    for (case, operation, body) in [
        (
            "an event-source create stating a token, on a bus that does not exist",
            CreateEventSource::<InMemoryEngine>::NAME,
            encoded::<CreateEventSource<InMemoryEngine>>(&create_source(
                "orphan-source",
                &absent,
                Some("an-orphan-source-token"),
            )),
        ),
        (
            "a subscriber create stating a token, on a bus that does not exist",
            CreateSubscriber::<InMemoryEngine>::NAME,
            encoded::<CreateSubscriber<InMemoryEngine>>(&create_subscriber(
                "orphan-subscriber",
                &absent,
                Some("an-orphan-subscriber-token"),
            )),
        ),
    ] {
        let (status, body) = wire.send(operation, body).await;
        assert_eq!(
            status, RESOURCE_NOT_FOUND_STATUS,
            "case {case:?}: expected the bus the request names to decide it with HTTP \
             {RESOURCE_NOT_FOUND_STATUS}, got {status} with {:?}",
            rendered(&body)
        );
        let (code, message) = refusal(case, &body);
        assert_eq!(
            code, RESOURCE_NOT_FOUND_EXCEPTION,
            "case {case:?}: expected {RESOURCE_NOT_FOUND_EXCEPTION}, got {code:?} with {message:?}"
        );
    }
}

/// The served complement: the same creates stating a usable token on a bus that IS there mint
/// their resources, each read back through that resource's own Describe — so the refusal
/// reaches only a create that carries no value in the member.
#[tokio::test]
async fn a_create_stating_a_token_on_a_live_bus_mints_its_resource() {
    let wire = Wire::new();
    let bus = wire
        .active_bus("the bus the creates address", "token-served-bus")
        .await;

    let case = "an event-source create stating a token";
    let created = wire
        .ok::<CreateEventSource<InMemoryEngine>>(
            case,
            &create_source("tokened-source", &bus, Some("a-source-token")),
        )
        .await;
    let source_arn = created.event_source_arn.clone().unwrap_or_else(|| {
        panic!("case {case:?}: expected a minted EventSourceArn, got {created:?}")
    });
    let read = wire
        .ok::<DescribeEventSource<InMemoryEngine>>(
            case,
            &DescribeEventSourceInput {
                event_source_arn: source_arn,
            },
        )
        .await;
    assert_eq!(
        read.event_bus_arn.as_deref(),
        Some(bus.as_str()),
        "case {case:?}: the stored source must sit on the bus the create named, got {:?}",
        read.event_bus_arn
    );

    let case = "a subscriber create stating a token";
    let created = wire
        .ok::<CreateSubscriber<InMemoryEngine>>(
            case,
            &create_subscriber("tokened-subscriber", &bus, Some("a-subscriber-token")),
        )
        .await;
    let subscriber_arn = created.subscriber_arn.clone().unwrap_or_else(|| {
        panic!("case {case:?}: expected a minted SubscriberArn, got {created:?}")
    });
    let read = wire
        .ok::<DescribeSubscriber<InMemoryEngine>>(
            case,
            &DescribeSubscriberInput { subscriber_arn },
        )
        .await;
    assert_eq!(
        read.event_bus_arn.as_deref(),
        Some(bus.as_str()),
        "case {case:?}: the stored subscriber must sit on the bus the create named, got {:?}",
        read.event_bus_arn
    );
}

/// Where the requirement STOPS: the create of the event bus itself omits the member and is
/// served, the bus minted and read back through its own Describe — recorded behaviour has such
/// a create answered with the bus, so the requirement reaches the creates of a resource ON a
/// bus and not the create of the bus.
#[tokio::test]
async fn a_bus_create_omitting_the_member_is_served() {
    let wire = Wire::new();
    let case = "a bus create omitting the member";
    let created = wire
        .ok::<CreateEventBus<InMemoryEngine>>(case, &create_bus("tokenless-bus", None))
        .await;
    let minted = created
        .event_bus_arn
        .clone()
        .unwrap_or_else(|| panic!("case {case:?}: expected a minted EventBusArn, got {created:?}"));
    let read = wire
        .ok::<DescribeEventBus<InMemoryEngine>>(
            case,
            &DescribeEventBusInput {
                event_bus_arn: minted,
            },
        )
        .await;
    assert_eq!(
        read.name.as_deref(),
        Some("tokenless-bus"),
        "case {case:?}: the stored bus must carry the name the create asked for, got {:?}",
        read.name
    );
}
