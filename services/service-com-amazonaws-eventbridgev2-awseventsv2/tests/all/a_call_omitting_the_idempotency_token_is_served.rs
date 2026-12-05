// SPDX-License-Identifier: CC0-1.0

//! What a call of this service that is idempotent on a token answers when the request states
//! that member NOT AT ALL — read where a client reads it: off the `rpcv2Cbor` wire, and, for
//! the delivery the served calls make possible, in the messages the target queue holds.
//!
//! The rule under test: **a call of this service that models `ClientToken` as
//! `@idempotencyToken` rather than `@required` is SERVED when the request OMITS that member:
//! the call is then idempotent on nothing and mints (or rotates) its resource like any other,
//! and the resource is readable afterwards through its own read. Only a request that STATES the
//! member with a value of zero length states the parameter with nothing in it, and that
//! parameter is MISSING: `400` `InvalidInputException` whose whole `Message` is
//! `ClientToken is required` (`crate::an_idempotency_token_is_required` spans that half over
//! every call that takes the member, `crate::idempotency_token_value_boundary` the values the
//! member may carry).**
//!
//! `smithy_query(query="shape",
//! shape="CreateEventBusRequest,CreateEventSourceRequest,CreateSubscriberRequest,RotateWebhookCredentialsRequest")`
//! shows `ClientToken` on exactly those four inputs — `@idempotencyToken`, `@length` 1..64,
//! `@pattern` `^[\u0021-\u007E]+$`, and in none of the four `required` lists — and the member's
//! own documentation says "The SDK generates one automatically when the field is omitted", so a
//! request that omits it is a request no client was required to fill in. Recorded behaviour of
//! this service is the same way round: the corpus serves a `CreateEventBus` whose request
//! carries no `ClientToken` member at all.
//!
//! The rows span what the rule generalises over:
//!
//! * every call that takes the member — the creates of a bus, of an EventSource and of a
//!   subscriber, and the rotation of a webhook credential — so the rule is keyed to no one
//!   operation and to creates alone;
//! * what each served call left behind, read back through that resource's own Describe;
//! * the boundary against its neighbour: the SAME create stating the member with nothing in it
//!   is still refused for the parameter;
//! * and the consequence a client observes of the creates being served: a bus and a subscriber
//!   created with the member omitted deliver a published event to the subscriber's Amazon SQS
//!   target, so that queue's `ApproximateNumberOfMessages` counts the delivered events and
//!   falls back to zero once they are taken off the queue — over rows differing in HOW MANY
//!   events the publish carries, since that counter is a function of the queue's contents.
//!
//! Nothing here waits on the wall clock: a publish performs the deliveries it has made due
//! before it answers, so the read that follows it is a read of a settled queue, and the one
//! wait is for a bus to REPORT `ACTIVE`, polled for that CONDITION under a generous deadline.

use std::time::Instant;

use engine::InMemoryEngine;
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_eventbridgev2_awseventsv2 as eventsv2;

use eventsv2::ops::create_event_bus::CreateEventBus;
use eventsv2::ops::create_event_source::CreateEventSource;
use eventsv2::ops::create_subscriber::CreateSubscriber;
use eventsv2::ops::describe_event_bus::DescribeEventBus;
use eventsv2::ops::describe_event_source::DescribeEventSource;
use eventsv2::ops::describe_subscriber::DescribeSubscriber;
use eventsv2::ops::put_events::PutEvents;
use eventsv2::ops::rotate_webhook_credentials::RotateWebhookCredentials;
use eventsv2::ops::types::{
    CreateEventBusInput, CreateSubscriberInput, DescribeEventBusInput, DescribeEventSourceInput,
    DescribeSubscriberInput, InvokeConfiguration, PutEventsInput, PutEventsRequestEntry,
    RotateWebhookCredentialsInput,
};

use crate::modelled_input_refusal::{
    assert_refused, create_bus, create_source, create_subscriber, Wire, CLIENT_TOKEN_REQUIRED,
    INVALID_INPUT_EXCEPTION,
};
use crate::subscriber_delivery::{
    emulator, eventsv2_ok, given_queue, queue_depth, received_bodies, PATIENCE, POLL_INTERVAL,
};
use crate::webhook_event_source::{static_token, webhook, Webhooks};

/// The status the refusal of a stated-but-empty member is served on:
/// `InvalidInputException`'s own `@httpError(400)`.
const INVALID_INPUT_STATUS: u16 = 400;

/// The role a subscriber's `InvokeConfiguration` names, of the modelled `RoleArn` shape.
const ROLE_ARN: &str = "arn:aws:iam::000000000000:role/event-delivery";

/// The `State` an event bus reports once its asynchronous provisioning has settled, which is
/// what `CreateSubscriber` requires of the bus it names.
/// Source: `smithy_query(query="shape", shape="BusState")`.
const ACTIVE: &str = "ACTIVE";

// ---------------------------------------------------------------------------
// The rule, over every call that takes the member
// ---------------------------------------------------------------------------

/// Every create of this service is served when the request omits the member, and the resource
/// each one minted is readable afterwards through that resource's own Describe.
#[tokio::test]
async fn every_create_omitting_the_idempotency_token_is_served() {
    let wire = Wire::new();
    let bus = wire
        .active_bus("the bus the creates address", "omitted-token-host-bus")
        .await;

    let case = "a bus create omitting the member";
    let created = wire
        .ok::<CreateEventBus<InMemoryEngine>>(case, &create_bus("omitted-token-bus", None))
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
        Some("omitted-token-bus"),
        "case {case:?}: the stored bus must carry the name the create asked for, got {:?}",
        read.name
    );

    let case = "an event-source create omitting the member";
    let created = wire
        .ok::<CreateEventSource<InMemoryEngine>>(
            case,
            &create_source("omitted-token-source", &bus, None),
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

    let case = "a subscriber create omitting the member";
    let created = wire
        .ok::<CreateSubscriber<InMemoryEngine>>(
            case,
            &create_subscriber("omitted-token-subscriber", &bus, None),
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

    // The boundary against the neighbouring reading, on the same create: a member STATED with
    // nothing in it is still the missing parameter, and mints nothing.
    let case = "a bus create stating the member empty";
    let (status, body) = wire
        .call::<CreateEventBus<InMemoryEngine>>(&create_bus("empty-token-bus", Some("")))
        .await;
    assert_refused(
        case,
        status,
        &body,
        INVALID_INPUT_STATUS,
        INVALID_INPUT_EXCEPTION,
        Some(CLIENT_TOKEN_REQUIRED),
    );
}

/// The one operation that takes the member and mints no resource — the rotation of a webhook
/// credential — is served when the request omits it too, and does rotate.
#[tokio::test]
async fn a_rotation_omitting_the_idempotency_token_is_served() {
    let wire = Webhooks::new();
    let case = "the webhook EventSource the rotation addresses";
    let (source_arn, secret_arn) = wire
        .webhook_source(
            case,
            "omitted-token-webhook",
            webhook(static_token(Some("the-first-token"))),
        )
        .await;
    let before = wire.credential(case, &secret_arn).await;

    let case = "a rotation omitting the member";
    let rotated = wire
        .ok::<RotateWebhookCredentials<InMemoryEngine>>(
            case,
            &RotateWebhookCredentialsInput {
                event_source_arn: source_arn.clone(),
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
// What the served creates make observable: the target queue's own depth
// ---------------------------------------------------------------------------

/// A bus called `name` created with the idempotency-token member OMITTED, polled until it
/// REPORTS `ACTIVE` — the state `CreateSubscriber` requires of it.
///
/// Provisioning is asynchronous, so this looks again for the CONDITION under a generous
/// deadline rather than waiting a fixed time.
async fn tokenless_active_bus(router: &MultiServiceRouter, case: &str, name: &str) -> String {
    let created = eventsv2_ok::<CreateEventBus<InMemoryEngine>>(
        router,
        &CreateEventBusInput {
            name: name.to_string(),
            // The member this suite is about, stated not at all.
            client_token: None,
            ..Default::default()
        },
        case,
    )
    .await;
    let arn = created
        .event_bus_arn
        .unwrap_or_else(|| panic!("case {case:?}: CreateEventBus reported no EventBusArn"));

    let deadline = Instant::now() + PATIENCE;
    loop {
        let described = eventsv2_ok::<DescribeEventBus<InMemoryEngine>>(
            router,
            &DescribeEventBusInput {
                event_bus_arn: arn.clone(),
            },
            case,
        )
        .await;
        if described.state.as_deref() == Some(ACTIVE) {
            return arn;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the bus {arn} never reported {ACTIVE}, last state {:?}",
            described.state
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// A subscriber on `event_bus_arn` delivering to `target_arn`, created with the
/// idempotency-token member OMITTED.
async fn tokenless_subscriber(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    event_bus_arn: &str,
    target_arn: &str,
) {
    let created = eventsv2_ok::<CreateSubscriber<InMemoryEngine>>(
        router,
        &CreateSubscriberInput {
            name: name.to_string(),
            event_bus_arn: event_bus_arn.to_string(),
            invoke_configuration: InvokeConfiguration {
                role_arn: ROLE_ARN.to_string(),
                target_arn: target_arn.to_string(),
                ..Default::default()
            },
            // The member this suite is about, stated not at all.
            client_token: None,
            ..Default::default()
        },
        case,
    )
    .await;
    assert!(
        created.subscriber_arn.is_some(),
        "case {case:?}: CreateSubscriber must report a SubscriberArn, got {created:?}"
    );
}

/// One event entry carrying `index` in its payload, so the events of one publish are distinct
/// documents rather than one event repeated (which this service would deduplicate).
fn entry(index: usize) -> PutEventsRequestEntry {
    PutEventsRequestEntry {
        source: "orders.service".to_string(),
        detail_type: "order.created".to_string(),
        detail: Some(format!(r#"{{"orderId":"A-{index}"}}"#)),
        ..Default::default()
    }
}

/// The consequence of the creates being served, where a client watching the target observes
/// it: events published to a bus created with no idempotency token reach the Amazon SQS queue
/// a subscriber created the same way targets, so that queue's `ApproximateNumberOfMessages`
/// counts them — and reports zero again once they are taken off the queue.
#[tokio::test]
async fn a_tokenless_bus_and_subscriber_deliver_their_events_to_the_target_queue() {
    // How many events the publish of each row carries. The counter is a function of the
    // queue's contents, so the rows differ in that count rather than only in their names.
    for published in [1_usize, 2, 5] {
        let case: &str = &format!("a publish of {published} event(s)");
        let router = emulator();
        let (queue_url, queue_arn) =
            given_queue(&router, case, &format!("tokenless-target-{published}")).await;
        let bus = tokenless_active_bus(&router, case, &format!("tokenless-bus-{published}")).await;
        tokenless_subscriber(
            &router,
            case,
            &format!("tokenless-subscriber-{published}"),
            &bus,
            &queue_arn,
        )
        .await;

        // Before the publish the queue holds nothing, so the count below is what the
        // deliveries put there.
        let depth = queue_depth(&router, case, &queue_url).await;
        assert_eq!(
            depth, 0,
            "case {case:?}: the target queue must start empty, got {depth}"
        );

        let answer = eventsv2_ok::<PutEvents<InMemoryEngine>>(
            &router,
            &PutEventsInput {
                event_bus_arn: bus.clone(),
                entries: (0..published).map(entry).collect(),
                deduplication_configuration: None,
            },
            case,
        )
        .await;
        assert_eq!(
            answer.failed_entry_count, 0,
            "case {case:?}: every entry must be accepted, got {answer:?}"
        );

        // The publish performs what it owes before it answers, so the queue's own depth is
        // already what the subscriber was owed.
        let depth = queue_depth(&router, case, &queue_url).await;
        assert_eq!(
            depth, published as u64,
            "case {case:?}: expected the queue to report {published} available message(s), got \
             {depth}"
        );

        let bodies = received_bodies(&router, case, &queue_url, published).await;
        assert_eq!(
            bodies.len(),
            published,
            "case {case:?}: expected {published} delivered message(s), got {bodies:?}"
        );

        // And the counter follows the queue's contents the other way too: every delivered
        // message has been read and deleted, so nothing is available any more.
        let depth = queue_depth(&router, case, &queue_url).await;
        assert_eq!(
            depth, 0,
            "case {case:?}: expected the drained queue to report no available message, got \
             {depth}"
        );
    }
}
