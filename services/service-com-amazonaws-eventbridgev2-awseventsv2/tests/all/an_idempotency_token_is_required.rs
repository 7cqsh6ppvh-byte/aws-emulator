// SPDX-License-Identifier: CC0-1.0

//! What a call of this service that is idempotent on a token answers when the request
//! carries no value in that member — read where a client reads it: off the `rpcv2Cbor` wire.
//!
//! The rule under test: **`ClientToken` is `@idempotencyToken` and not `@required`, which is
//! why a code-generated client fills it in — so a request that OMITS the member states no
//! idempotency at all and is a legal non-idempotent call, served like any other, while a
//! request that STATES the member with a value of ZERO LENGTH (which is no value the member
//! could carry, its `@length` starting at one) states that parameter with nothing in it: the
//! call is refused `400` `InvalidInputException` whose
//! whole `Message` is `ClientToken is required`, decided from the REQUEST alone and so
//! answered before the resource the request names is resolved, and the call writes nothing.**
//!
//! `smithy_query(query="shape",
//! shape="CreateEventBusRequest,CreateEventSourceRequest,CreateSubscriberRequest,RotateWebhookCredentialsRequest")`
//! shows `ClientToken` on exactly those four inputs — `@idempotencyToken`, `@length` 1..64,
//! `@pattern` `^[\u0021-\u007E]+$`, none of them `@required`, which is why a code-generated
//! client fills it in — and those are the four calls this suite drives;
//! `InvalidInputException` ("A request parameter is missing or not
//! valid.", `@httpError` 400) is the error the model lists as a common error of every
//! operation. The refusal names the member and nothing else: no value of the request and
//! nothing of this service's state is interpolated into it.
//!
//! The rows span what the rule generalises over:
//!
//! * every operation that takes the token — the creates of a bus, of an EventSource and of a
//!   subscriber, and the rotation of a webhook credential — so the rule is keyed to no one
//!   operation and to creates alone;
//! * whether the resource the request names is there or not: either way the refusal is for
//!   the TOKEN, which is what says it is decided before the resource is resolved;
//! * the complement — the same request stating a usable token is served and the resource it
//!   minted is read back through that resource's own Describe;
//! * the other complement — the same request OMITTING the member is served too, and the
//!   resource it minted read back the same way;
//! * and the operations that take no token at all, served without one, so nothing of this
//!   service's surface asks for a member it never takes.
//!
//! Nothing here waits on the wall clock: the one wait is for a bus to REPORT `ACTIVE`,
//! polled for that CONDITION under a generous deadline by the shared harness.

use engine::InMemoryEngine;
use smithy_server_runtime::Operation;

use service_com_amazonaws_eventbridgev2_awseventsv2 as eventsv2;

use eventsv2::ops::create_event_bus::CreateEventBus;
use eventsv2::ops::create_event_source::CreateEventSource;
use eventsv2::ops::create_subscriber::CreateSubscriber;
use eventsv2::ops::delete_event_bus::DeleteEventBus;
use eventsv2::ops::describe_event_bus::DescribeEventBus;
use eventsv2::ops::describe_event_source::DescribeEventSource;
use eventsv2::ops::describe_subscriber::DescribeSubscriber;
use eventsv2::ops::list_event_buses::ListEventBuses;
use eventsv2::ops::list_event_sources::ListEventSources;
use eventsv2::ops::list_subscribers::ListSubscribers;
use eventsv2::ops::rotate_webhook_credentials::RotateWebhookCredentials;
use eventsv2::ops::types::{
    DeleteEventBusInput, DescribeEventBusInput, DescribeEventSourceInput, DescribeSubscriberInput,
    ListEventBusesInput, ListEventSourcesInput, ListSubscribersInput,
    RotateWebhookCredentialsInput, UpdateEventBusInput,
};
use eventsv2::ops::update_event_bus::UpdateEventBus;

use crate::modelled_input_refusal::{
    create_bus, create_source, create_subscriber, encoded, refusal, rendered, unminted_arn, Wire,
    INVALID_INPUT_EXCEPTION, REGION, RESOURCE_NOT_FOUND_EXCEPTION,
};
use crate::webhook_event_source::{static_token, webhook, Webhooks};

/// The whole `Message` of the refusal of a request that states no value in the member: the
/// fixed text of the missing-parameter class, whose one variable part is the member
/// name the model declares.
const CLIENT_TOKEN_REQUIRED: &str = "ClientToken is required";

/// The status that refusal is served on: `InvalidInputException`'s own `@httpError(400)`.
const INVALID_INPUT_STATUS: u16 = 400;

/// A page size inside `MaxResults`' modelled `@range` that holds everything a case creates.
const WHOLE_PAGE: i32 = 50;

/// The one way a request states no value in the member: stating it with a value of zero
/// length — `ClientToken`'s own `@length` starts at one, so that is no token the member could
/// carry. OMITTING the member is NOT one of them: the member is not `@required`, so a request
/// that leaves it out asks for a non-idempotent call and is served
/// ([`every_call_omitting_the_member_is_served`]).
/// Source: `smithy_query(query="shape", shape="ClientToken")`.
const STATES_NO_VALUE: [(&str, Option<&str>); 1] = [("stating the member empty", Some(""))];

/// Assert `status` and the body are the refusal of a request that states no value in the
/// member.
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

/// The names of every event bus this emulator holds.
async fn bus_names(wire: &Wire, case: &str) -> Vec<String> {
    wire.ok::<ListEventBuses<InMemoryEngine>>(
        case,
        &ListEventBusesInput {
            max_results: WHOLE_PAGE,
            ..Default::default()
        },
    )
    .await
    .event_buses
    .unwrap_or_default()
    .into_iter()
    .filter_map(|held| held.name)
    .collect()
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

// ---------------------------------------------------------------------------
// The rule, over every create
// ---------------------------------------------------------------------------

/// Every create of this service refuses a request that states no value in the member —
/// whichever way it states none, whichever create it is and whether or not the bus it names
/// is there — and each refused create mints nothing.
#[tokio::test]
async fn every_create_refuses_a_request_that_states_no_token() {
    let wire = Wire::new();
    let live = wire.active_bus("the bus the creates address", "token-rule-bus").await;
    let absent = unminted_arn(REGION, "no-such-bus", "zzzzzzzzzzzzzzzzzzzzzzzzz");

    for (how, token) in STATES_NO_VALUE {
        // (case, operation, the request body)
        let rows: Vec<(String, &str, Vec<u8>)> = vec![
            (
                format!("a bus create {how}"),
                CreateEventBus::<InMemoryEngine>::NAME,
                encoded::<CreateEventBus<InMemoryEngine>>(&create_bus("tokenless-bus", token)),
            ),
            (
                format!("an event-source create {how}"),
                CreateEventSource::<InMemoryEngine>::NAME,
                encoded::<CreateEventSource<InMemoryEngine>>(&create_source(
                    "tokenless-source",
                    &live,
                    token,
                )),
            ),
            (
                format!("a subscriber create {how}"),
                CreateSubscriber::<InMemoryEngine>::NAME,
                encoded::<CreateSubscriber<InMemoryEngine>>(&create_subscriber(
                    "tokenless-subscriber",
                    &live,
                    token,
                )),
            ),
            (
                // The token is read before the bus the request names is resolved, so a
                // request wrong in both ways is refused for the token and not for the bus.
                format!("an event-source create {how}, on a bus that does not exist"),
                CreateEventSource::<InMemoryEngine>::NAME,
                encoded::<CreateEventSource<InMemoryEngine>>(&create_source(
                    "tokenless-orphan-source",
                    &absent,
                    token,
                )),
            ),
            (
                format!("a subscriber create {how}, on a bus that does not exist"),
                CreateSubscriber::<InMemoryEngine>::NAME,
                encoded::<CreateSubscriber<InMemoryEngine>>(&create_subscriber(
                    "tokenless-orphan-subscriber",
                    &absent,
                    token,
                )),
            ),
        ];

        for (case, operation, body) in rows {
            let (status, body) = wire.send(operation, body).await;
            assert_token_required(&case, status, &body);
        }
    }

    // Nothing any refused create named was written: no bus of that name, and the live bus
    // holds neither the source nor the subscriber the refusals named.
    let case = "what the refused creates left behind";
    let buses = bus_names(&wire, case).await;
    assert!(
        !buses.contains(&"tokenless-bus".to_string()),
        "case {case:?}: a refused create must mint no bus, got {buses:?}"
    );
    let sources = source_names(&wire, case, &live).await;
    assert!(
        sources.is_empty(),
        "case {case:?}: a refused create must mint no event source, got {sources:?}"
    );
    let subscribers = subscriber_names(&wire, case, &live).await;
    assert!(
        subscribers.is_empty(),
        "case {case:?}: a refused create must mint no subscriber, got {subscribers:?}"
    );
}

/// The other side of the rule, on the resource the request names: a create whose token IS
/// usable but whose bus is not there is answered about the BUS, so the refusal above belongs
/// to the token and the not-found path is still reached when the token is stated.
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
            status, 404,
            "case {case:?}: expected the bus the request names to decide it, got {status} with \
             {:?}",
            rendered(&body)
        );
        let (code, message) = refusal(case, &body);
        assert_eq!(
            code, RESOURCE_NOT_FOUND_EXCEPTION,
            "case {case:?}: expected {RESOURCE_NOT_FOUND_EXCEPTION}, got {code:?} with {message:?}"
        );
    }
}

/// The complement: the SAME requests stating a usable token are served and mint their
/// resources, each read back through that resource's own Describe — so the refusal above
/// reaches only the request that states no value in the member.
#[tokio::test]
async fn the_same_create_stating_a_token_is_served() {
    let wire = Wire::new();
    let bus = wire.active_bus("the bus the creates address", "served-token-bus").await;

    let case = "a bus create stating a token";
    let created = wire
        .ok::<CreateEventBus<InMemoryEngine>>(case, &create_bus("tokened-bus", Some("a-bus-token")))
        .await;
    let minted = created
        .event_bus_arn
        .clone()
        .unwrap_or_else(|| panic!("case {case:?}: expected a minted EventBusArn, got {created:?}"));
    let read = wire
        .ok::<DescribeEventBus<InMemoryEngine>>(
            case,
            &DescribeEventBusInput {
                event_bus_arn: minted.clone(),
            },
        )
        .await;
    assert_eq!(
        read.name.as_deref(),
        Some("tokened-bus"),
        "case {case:?}: the stored bus must carry the name the create asked for, got {:?}",
        read.name
    );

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
                event_source_arn: source_arn.clone(),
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
            &DescribeSubscriberInput {
                subscriber_arn: subscriber_arn.clone(),
            },
        )
        .await;
    assert_eq!(
        read.event_bus_arn.as_deref(),
        Some(bus.as_str()),
        "case {case:?}: the stored subscriber must sit on the bus the create named, got {:?}",
        read.event_bus_arn
    );
}

// ---------------------------------------------------------------------------
// The rule on a call that is not a create
// ---------------------------------------------------------------------------

/// The one operation that takes the token and mints no resource — the rotation of a webhook
/// credential — is held to the same rule: a request that states no value in the member is
/// refused for the token, whichever way it states none and whether or not the EventSource it
/// names is there, and the credential the EventSource holds is left exactly as it was.
#[tokio::test]
async fn a_rotation_refuses_a_request_that_states_no_token() {
    let wire = Webhooks::new();
    let case = "the webhook EventSource the rotations address";
    let (source_arn, secret_arn) = wire
        .webhook_source(
            case,
            "token-rule-webhook",
            webhook(static_token(Some("the-first-token"))),
        )
        .await;
    let before = wire.credential(case, &secret_arn).await;

    // A well-formed `WebhookEventSourceArn` this service never minted: the modelled pattern
    // pins the identifier segment at 25 characters.
    // Source: `smithy_query(query="shape", shape="WebhookEventSourceArn")`.
    let absent = format!(
        "arn:aws:events:{REGION}:000000000000:event-sourcev2/webhook/no-such-source/\
         zzzzzzzzzzzzzzzzzzzzzzzzz"
    );

    for (how, token) in STATES_NO_VALUE {
        for (where_it_points, arn) in [
            ("an EventSource that is there", source_arn.as_str()),
            ("an EventSource that does not exist", absent.as_str()),
        ] {
            let case = format!("a rotation {how}, of {where_it_points}");
            let (status, body) = wire
                .call::<RotateWebhookCredentials<InMemoryEngine>>(
                    &RotateWebhookCredentialsInput {
                        event_source_arn: arn.to_string(),
                        credential: None,
                        client_token: token.map(str::to_string),
                    },
                )
                .await;
            assert_token_required(&case, status, &body);
        }
    }

    let case = "what the refused rotations left behind";
    assert_eq!(
        wire.credential(case, &secret_arn).await,
        before,
        "case {case:?}: a refused rotation must rotate nothing, so the credential is unchanged"
    );

    // The complement: a request that states a usable token is served and does rotate.
    for (case, client_token) in [(
        "a rotation stating a token",
        Some("a-rotation-token".to_string()),
    )] {
        let before = wire.credential(case, &secret_arn).await;
        let rotated = wire
            .ok::<RotateWebhookCredentials<InMemoryEngine>>(
                case,
                &RotateWebhookCredentialsInput {
                    event_source_arn: source_arn.clone(),
                    credential: None,
                    client_token,
                },
            )
            .await;
        assert_eq!(
            rotated.secret_arn, secret_arn,
            "case {case:?}: a rotation leaves the SecretArn unchanged, got {:?}",
            rotated.secret_arn
        );
        assert_ne!(
            wire.credential(case, &secret_arn).await,
            before,
            "case {case:?}: a served rotation must replace the credential that was there"
        );
    }
}

// ---------------------------------------------------------------------------
// The other half of the rule: the member OMITTED
// ---------------------------------------------------------------------------

/// The member is `@idempotencyToken` and not `@required`, so a request that OMITS it asks for
/// a non-idempotent call and is SERVED — by every call that takes the member, whether it
/// mints a resource or rotates a credential — and what it minted is read back through that
/// resource's own Describe. A create that omits the member and names a bus that is not there
/// is answered about the BUS, which is what says nothing refuses the absent member ahead of
/// the resource.
#[tokio::test]
async fn every_call_omitting_the_member_is_served() {
    let wire = Wire::new();
    let bus = wire
        .active_bus("the bus the creates address", "tokenless-served-bus")
        .await;

    let case = "a bus create omitting the member";
    let created = wire
        .ok::<CreateEventBus<InMemoryEngine>>(case, &create_bus("tokenless-served", None))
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
        Some("tokenless-served"),
        "case {case:?}: the stored bus must carry the name the create asked for, got {:?}",
        read.name
    );

    let case = "an event-source create omitting the member";
    let created = wire
        .ok::<CreateEventSource<InMemoryEngine>>(
            case,
            &create_source("tokenless-served-source", &bus, None),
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

    let case = "a subscriber create omitting the member";
    let created = wire
        .ok::<CreateSubscriber<InMemoryEngine>>(
            case,
            &create_subscriber("tokenless-served-subscriber", &bus, None),
        )
        .await;
    let subscriber_arn = created.subscriber_arn.clone().unwrap_or_else(|| {
        panic!("case {case:?}: expected a minted SubscriberArn, got {created:?}")
    });
    let read = wire
        .ok::<DescribeSubscriber<InMemoryEngine>>(
            case,
            &DescribeSubscriberInput {
                subscriber_arn,
            },
        )
        .await;
    assert_eq!(
        read.event_bus_arn.as_deref(),
        Some(bus.as_str()),
        "case {case:?}: the stored subscriber must sit on the bus the create named, got {:?}",
        read.event_bus_arn
    );

    // And a create that omits the member and names a bus this service holds nothing for is
    // answered about that bus: the absent member refuses nothing ahead of the lookup.
    let absent = unminted_arn(REGION, "no-such-bus", "zzzzzzzzzzzzzzzzzzzzzzzzz");
    for (case, operation, body) in [
        (
            "an event-source create omitting the member, on a bus that does not exist",
            CreateEventSource::<InMemoryEngine>::NAME,
            encoded::<CreateEventSource<InMemoryEngine>>(&create_source(
                "tokenless-orphan-served-source",
                &absent,
                None,
            )),
        ),
        (
            "a subscriber create omitting the member, on a bus that does not exist",
            CreateSubscriber::<InMemoryEngine>::NAME,
            encoded::<CreateSubscriber<InMemoryEngine>>(&create_subscriber(
                "tokenless-orphan-served-subscriber",
                &absent,
                None,
            )),
        ),
    ] {
        let (status, body) = wire.send(operation, body).await;
        assert_eq!(
            status, 404,
            "case {case:?}: expected the bus the request names to decide it, got {status} with \
             {:?}",
            rendered(&body)
        );
        let (code, message) = refusal(case, &body);
        assert_eq!(
            code, RESOURCE_NOT_FOUND_EXCEPTION,
            "case {case:?}: expected {RESOURCE_NOT_FOUND_EXCEPTION}, got {code:?} with \
             {message:?}"
        );
    }
}

/// The same half of the rule on the one call that takes the token and mints no resource: a
/// rotation that OMITS the member is served and does rotate the credential it addresses.
#[tokio::test]
async fn a_rotation_omitting_the_member_is_served() {
    let wire = Webhooks::new();
    let case = "the webhook EventSource the rotation addresses";
    let (source_arn, secret_arn) = wire
        .webhook_source(
            case,
            "tokenless-rotation-webhook",
            webhook(static_token(Some("the-first-token"))),
        )
        .await;
    let before = wire.credential(case, &secret_arn).await;

    let case = "a rotation omitting the member";
    let rotated = wire
        .ok::<RotateWebhookCredentials<InMemoryEngine>>(
            case,
            &RotateWebhookCredentialsInput {
                event_source_arn: source_arn,
                credential: None,
                client_token: None,
            },
        )
        .await;
    assert_eq!(
        rotated.secret_arn, secret_arn,
        "case {case:?}: a rotation leaves the SecretArn unchanged, got {:?}",
        rotated.secret_arn
    );
    assert_ne!(
        wire.credential(case, &secret_arn).await,
        before,
        "case {case:?}: a served rotation must replace the credential that was there"
    );
}

// ---------------------------------------------------------------------------
// The operations that take no token at all
// ---------------------------------------------------------------------------

/// An operation whose input declares no `ClientToken` is served without one, so the rule
/// reaches exactly the calls that take the member: a listing, a read, an update and a
/// delete, each driven with no token anywhere in the request.
#[tokio::test]
async fn an_operation_that_takes_no_idempotency_token_is_served_without_one() {
    let wire = Wire::new();
    let case = "the bus the read, the listing, the update and the delete address";
    let bus = wire.active_bus(case, "token-scope-bus").await;

    let case = "ListEventBuses";
    let listed = wire
        .ok::<ListEventBuses<InMemoryEngine>>(
            case,
            &ListEventBusesInput {
                max_results: WHOLE_PAGE,
                ..Default::default()
            },
        )
        .await;
    assert!(
        listed.event_buses.as_ref().is_some_and(|buses| buses
            .iter()
            .any(|held| held.event_bus_arn.as_deref() == Some(bus.as_str()))),
        "case {case:?}: expected the listing to hold the live bus, got {listed:?}"
    );

    let case = "DescribeEventBus";
    let read = wire
        .ok::<DescribeEventBus<InMemoryEngine>>(
            case,
            &DescribeEventBusInput {
                event_bus_arn: bus.clone(),
            },
        )
        .await;
    assert_eq!(
        read.event_bus_arn.as_deref(),
        Some(bus.as_str()),
        "case {case:?}: expected the bus the read addressed, got {:?}",
        read.event_bus_arn
    );

    let case = "UpdateEventBus";
    let updated = wire
        .ok::<UpdateEventBus<InMemoryEngine>>(
            case,
            &UpdateEventBusInput {
                event_bus_arn: bus.clone(),
                description: Some("updated without an idempotency token".to_string()),
                ..Default::default()
            },
        )
        .await;
    assert_eq!(
        updated.description.as_deref(),
        Some("updated without an idempotency token"),
        "case {case:?}: expected the update to apply what it carried, got {:?}",
        updated.description
    );

    let case = "DeleteEventBus";
    let (status, body) = wire
        .call::<DeleteEventBus<InMemoryEngine>>(&DeleteEventBusInput {
            event_bus_arn: bus.clone(),
        })
        .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the delete to be served without a token, got {status} with {:?}",
        rendered(&body)
    );
}
