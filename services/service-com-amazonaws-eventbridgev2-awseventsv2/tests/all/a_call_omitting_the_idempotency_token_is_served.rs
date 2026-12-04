// SPDX-License-Identifier: CC0-1.0

//! What a call of this service that takes an idempotency token answers when the request
//! OMITS that member — read where a client reads it: off the `rpcv2Cbor` wire.
//!
//! The rule under test: **`ClientToken` is `@idempotencyToken` and not `@required`, which is
//! why a code-generated client fills it in — so a request that OMITS the member states no
//! idempotency at all and asks for the non-idempotent call it is: EVERY call of this service
//! that takes the member serves such a request and does the work it names, and nothing is
//! refused for the member being absent. Only a member STATED with a value of zero length —
//! no value its `@length` starting at one could carry — states a parameter that is MISSING,
//! and that is the one refused `400` `InvalidInputException` whose whole `Message` is
//! `ClientToken is required`.**
//!
//! `smithy_query(query="operation",
//! operation="CreateEventBus,CreateEventSource,CreateSubscriber,RotateWebhookCredentials")`
//! shows `ClientToken` on exactly those four inputs — `@idempotencyToken`, `@length` 1..64,
//! `@pattern` `^[\u0021-\u007E]+$`, none of them `@required` — and those are the four calls
//! this suite drives. The same query lists `InvalidInputException` (`@httpError` 400),
//! `ResourceNotFoundException` (404) and `ResourceAlreadyExistsException` (409) on the creates,
//! which are the three answers the rows below tell apart.
//!
//! The rows span what the rule generalises over:
//!
//! * every call that takes the member — the creates of a bus, of an EventSource and of a
//!   subscriber, and the rotation of a webhook credential — so the rule is keyed to no one
//!   operation and to creates alone;
//! * each resource such a create mints, read back through that resource's own Describe;
//! * whether the event bus the request names is there or not: an absent member pre-empts
//!   nothing, so a create naming a bus that does not exist is still answered about the BUS;
//! * what "non-idempotent" means: a second call that omits the member replays nothing, so a
//!   repeat of the same name collides instead of handing back the first resource;
//! * and the complement that tells the two readings apart — the same requests STATING the
//!   member empty, refused for the missing parameter with nothing minted.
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
use eventsv2::ops::rotate_webhook_credentials::RotateWebhookCredentials;
use eventsv2::ops::types::{
    DescribeEventBusInput, DescribeEventSourceInput, DescribeSubscriberInput,
    RotateWebhookCredentialsInput,
};

use crate::modelled_input_refusal::{
    assert_refused, create_bus, create_source, create_subscriber, encoded, rendered, source_names,
    subscriber_names, unminted_arn, Wire, CLIENT_TOKEN_REQUIRED, INVALID_INPUT_EXCEPTION, REGION,
    RESOURCE_NOT_FOUND_EXCEPTION,
};
use crate::webhook_event_source::{static_token, webhook, Webhooks};

/// The status that refusal is served on: `InvalidInputException`'s own `@httpError(400)`.
const INVALID_INPUT_STATUS: u16 = 400;

/// The status an answer about a resource that is not there is served on:
/// `ResourceNotFoundException`'s own `@httpError(404)`.
const RESOURCE_NOT_FOUND_STATUS: u16 = 404;

/// The refusal a create of a name already taken answers, and the status the model gives it.
/// Source: `smithy_query(query="operation", operation="CreateEventBus")` —
/// `ResourceAlreadyExistsException`, `@httpError` 409.
const RESOURCE_ALREADY_EXISTS_EXCEPTION: &str = "ResourceAlreadyExistsException";
const RESOURCE_ALREADY_EXISTS_STATUS: u16 = 409;

/// The one way a request states no value in the member: stating it with a value of zero
/// length. The member OMITTED is the other half of the rule and is what this suite drives
/// everywhere else.
const STATED_EMPTY: Option<&str> = Some("");

// ---------------------------------------------------------------------------
// The rule: the member omitted is served, by every call that takes it
// ---------------------------------------------------------------------------

/// Every create of this service serves a request that OMITS the member and mints the resource
/// it names, each read back through that resource's own Describe — so the absence of the
/// member refuses nothing, whichever create it is.
#[tokio::test]
async fn every_create_omitting_the_member_is_served_and_mints_its_resource() {
    let wire = Wire::new();

    let case = "a bus create omitting the member";
    let created = wire
        .ok::<CreateEventBus<InMemoryEngine>>(case, &create_bus("tokenless-bus", None))
        .await;
    let bus = created
        .event_bus_arn
        .clone()
        .unwrap_or_else(|| panic!("case {case:?}: expected a minted EventBusArn, got {created:?}"));
    assert_eq!(
        created.state.as_deref(),
        Some("CREATING"),
        "case {case:?}: a create answers the bus it minted in its provisioning state, got {:?}",
        created.state
    );
    let read = wire
        .ok::<DescribeEventBus<InMemoryEngine>>(
            case,
            &DescribeEventBusInput {
                event_bus_arn: bus.clone(),
            },
        )
        .await;
    assert_eq!(
        read.name.as_deref(),
        Some("tokenless-bus"),
        "case {case:?}: the stored bus must carry the name the create asked for, got {:?}",
        read.name
    );
    wire.await_active(case, &bus).await;

    let case = "an event-source create omitting the member";
    let created = wire
        .ok::<CreateEventSource<InMemoryEngine>>(
            case,
            &create_source("tokenless-source", &bus, None),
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
            &create_subscriber("tokenless-subscriber", &bus, None),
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

    // And both resources are where a later caller looks for them.
    let case = "what the creates omitting the member left behind";
    let sources = source_names(&wire, case, &bus).await;
    assert!(
        sources.contains(&"tokenless-source".to_string()),
        "case {case:?}: the served create must mint its event source, got {sources:?}"
    );
    let subscribers = subscriber_names(&wire, case, &bus).await;
    assert!(
        subscribers.contains(&"tokenless-subscriber".to_string()),
        "case {case:?}: the served create must mint its subscriber, got {subscribers:?}"
    );
}

/// The one call that takes the member and mints no resource is held to the same rule: a
/// rotation that OMITS it is served and does replace the credential the EventSource holds.
#[tokio::test]
async fn a_rotation_omitting_the_member_rotates_the_credential() {
    let wire = Webhooks::new();
    let case = "the webhook EventSource the rotation addresses";
    let (source_arn, secret_arn) = wire
        .webhook_source(
            case,
            "tokenless-rotation-source",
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
// What an absent member does NOT pre-empt
// ---------------------------------------------------------------------------

/// A create that omits the member and names a bus this service holds nothing for is answered
/// about the BUS: the absent member refuses nothing, so the not-found answer is reached.
#[tokio::test]
async fn a_create_omitting_the_member_is_answered_about_the_bus_it_names() {
    let wire = Wire::new();
    let absent = unminted_arn(REGION, "no-such-bus", "zzzzzzzzzzzzzzzzzzzzzzzzz");

    for (case, operation, body) in [
        (
            "an event-source create omitting the member, on a bus that does not exist",
            CreateEventSource::<InMemoryEngine>::NAME,
            encoded::<CreateEventSource<InMemoryEngine>>(&create_source(
                "orphan-source",
                &absent,
                None,
            )),
        ),
        (
            "a subscriber create omitting the member, on a bus that does not exist",
            CreateSubscriber::<InMemoryEngine>::NAME,
            encoded::<CreateSubscriber<InMemoryEngine>>(&create_subscriber(
                "orphan-subscriber",
                &absent,
                None,
            )),
        ),
    ] {
        let (status, body) = wire.send(operation, body).await;
        assert_refused(
            case,
            status,
            &body,
            RESOURCE_NOT_FOUND_STATUS,
            RESOURCE_NOT_FOUND_EXCEPTION,
            None,
        );
    }
}

/// What the omission ASKS for: the call is not idempotent on anything, so a second request
/// that omits the member replays nothing — a repeat of the same name collides rather than
/// handing back the resource the first one minted.
#[tokio::test]
async fn a_call_omitting_the_member_is_not_idempotent_on_anything() {
    let wire = Wire::new();
    let bus = wire
        .active_bus("the bus the repeats address", "repeat-host-bus")
        .await;

    // (case, operation, the request body — the SAME request sent twice)
    let rows: Vec<(&str, &str, Vec<u8>)> = vec![
        (
            "a bus create repeated with the member omitted",
            CreateEventBus::<InMemoryEngine>::NAME,
            encoded::<CreateEventBus<InMemoryEngine>>(&create_bus("repeated-bus", None)),
        ),
        (
            "an event-source create repeated with the member omitted",
            CreateEventSource::<InMemoryEngine>::NAME,
            encoded::<CreateEventSource<InMemoryEngine>>(&create_source(
                "repeated-source",
                &bus,
                None,
            )),
        ),
        (
            "a subscriber create repeated with the member omitted",
            CreateSubscriber::<InMemoryEngine>::NAME,
            encoded::<CreateSubscriber<InMemoryEngine>>(&create_subscriber(
                "repeated-subscriber",
                &bus,
                None,
            )),
        ),
    ];

    for (case, operation, body) in rows {
        let (status, served) = wire.send(operation, body.clone()).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the first {operation} must be served, got {status} with {:?}",
            rendered(&served)
        );
        let (status, body) = wire.send(operation, body).await;
        assert_refused(
            case,
            status,
            &body,
            RESOURCE_ALREADY_EXISTS_STATUS,
            RESOURCE_ALREADY_EXISTS_EXCEPTION,
            None,
        );
    }
}

// ---------------------------------------------------------------------------
// The complement that tells the two readings apart
// ---------------------------------------------------------------------------

/// The other half of the rule, on the same requests: STATING the member with a value of zero
/// length states the parameter with nothing in it, which is that parameter MISSING — refused
/// `400` for the member, with nothing minted, on every call that takes it.
#[tokio::test]
async fn the_same_request_stating_the_member_empty_is_refused_for_the_parameter() {
    let wire = Wire::new();
    let bus = wire
        .active_bus("the bus the refused creates address", "empty-token-host-bus")
        .await;

    // (case, operation, the request body)
    let rows: Vec<(&str, &str, Vec<u8>)> = vec![
        (
            "a bus create stating the member empty",
            CreateEventBus::<InMemoryEngine>::NAME,
            encoded::<CreateEventBus<InMemoryEngine>>(&create_bus("empty-token-bus", STATED_EMPTY)),
        ),
        (
            "an event-source create stating the member empty",
            CreateEventSource::<InMemoryEngine>::NAME,
            encoded::<CreateEventSource<InMemoryEngine>>(&create_source(
                "empty-token-source",
                &bus,
                STATED_EMPTY,
            )),
        ),
        (
            "a subscriber create stating the member empty",
            CreateSubscriber::<InMemoryEngine>::NAME,
            encoded::<CreateSubscriber<InMemoryEngine>>(&create_subscriber(
                "empty-token-subscriber",
                &bus,
                STATED_EMPTY,
            )),
        ),
    ];

    for (case, operation, body) in rows {
        let (status, body) = wire.send(operation, body).await;
        assert_refused(
            case,
            status,
            &body,
            INVALID_INPUT_STATUS,
            INVALID_INPUT_EXCEPTION,
            Some(CLIENT_TOKEN_REQUIRED),
        );
    }

    let case = "what the refused creates left behind";
    let sources = source_names(&wire, case, &bus).await;
    assert!(
        sources.is_empty(),
        "case {case:?}: a create refused for the member must mint no event source, got \
         {sources:?}"
    );
    let subscribers = subscriber_names(&wire, case, &bus).await;
    assert!(
        subscribers.is_empty(),
        "case {case:?}: a create refused for the member must mint no subscriber, got \
         {subscribers:?}"
    );
}
