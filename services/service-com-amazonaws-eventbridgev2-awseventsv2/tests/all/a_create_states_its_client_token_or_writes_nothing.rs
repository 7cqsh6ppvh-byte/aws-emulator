// SPDX-License-Identifier: CC0-1.0

//! What a create of this service answers when the request states no value in the member the
//! create is idempotent ON — whatever ELSE the request carries — read where a client reads it:
//! off the `rpcv2Cbor` wire, and in the store afterwards.
//!
//! The rule under test: **a create of this service REQUIRES a usable `ClientToken`. A request
//! that states no value that member could carry — the member OMITTED, or stated with a value of
//! ZERO LENGTH, its `@length` starting at one — states that parameter with nothing in it, which
//! is the parameter MISSING: the create is refused `400` `InvalidInputException` whose whole
//! `Message` is `ClientToken is required`. The refusal is decided from the REQUEST alone, so it
//! does not depend on anything else the request carries and nothing the create named is
//! written; the SAME request stating a usable token is served and the resource it minted reads
//! back through that resource's own Describe.**
//!
//! `smithy_query(query="operation",
//! operation="CreateEventBus,CreateEventSource,CreateSubscriber")`: each create's input
//! declares `ClientToken` (`@idempotencyToken`, `@length` 1..64, `@pattern`
//! `^[\u0021-\u007E]+$`) and each lists `InvalidInputException` ("A request parameter is missing
//! or not valid.", `@httpError` 400), the error this service's model lists as a common error of
//! every operation. The refusal names the member and nothing else: no value of the request and
//! nothing of this service's state is interpolated into it.
//!
//! The rows span what the rule generalises over — the PAYLOAD the create carries, since the
//! rule is decided from one member alone:
//!
//! * the create with nothing but the member the model requires, and creates naming each
//!   optional member the shape declares beside it (a description, tags, a storage
//!   configuration);
//! * the published bounds of the resource NAME: the shortest name the grammar admits and one of
//!   exactly the length maximum, and a name carrying every punctuation character the grammar
//!   allows;
//! * each of the three creates, and for the two that name an event bus the bus being there —
//!   the request is refused for its own parameter either way
//!   (`crate::an_idempotency_token_is_required` drives the same rule against a bus that is NOT
//!   there, and over the rotation of a webhook credential);
//! * both ways a request states no value in the member.
//!
//! Nothing here waits on the wall clock: the one wait is for a bus to REPORT `ACTIVE`, polled
//! for that CONDITION under a generous deadline by the shared harness.

use std::collections::HashMap;

use engine::InMemoryEngine;

use service_com_amazonaws_eventbridgev2_awseventsv2 as eventsv2;

use eventsv2::ops::create_event_bus::CreateEventBus;
use eventsv2::ops::create_event_source::CreateEventSource;
use eventsv2::ops::create_subscriber::CreateSubscriber;
use eventsv2::ops::describe_event_bus::DescribeEventBus;
use eventsv2::ops::describe_event_source::DescribeEventSource;
use eventsv2::ops::describe_subscriber::DescribeSubscriber;
use eventsv2::ops::types::{
    CreateEventBusInput, DescribeEventBusInput, DescribeEventSourceInput, DescribeSubscriberInput,
    StorageConfiguration,
};

use crate::modelled_input_refusal::{
    assert_refused, bus_names, create_source, create_subscriber, fresh_client_token, source_names,
    subscriber_names, Wire, CLIENT_TOKEN_REQUIRED, INVALID_INPUT_EXCEPTION,
};

/// The status the refusal is served on: `InvalidInputException`'s own `@httpError(400)`.
const INVALID_INPUT_STATUS: u16 = 400;

/// The published bounds of `EventBusName`.
/// Source: `smithy_query(query="operation", operation="CreateEventBus")` — `Name` is
/// `@length` 1..256 with `@pattern` `^[A-Za-z0-9][\.\-_A-Za-z0-9]*$`.
const EVENT_BUS_NAME_MAX: usize = 256;

/// The published bounds of `RetentionPeriodInDays`.
/// Source: `smithy_query(query="shape", shape="StorageConfiguration")` — `@range` 1..365.
const RETENTION_FLOOR: i32 = 1;
const RETENTION_CEILING: i32 = 365;

/// Both ways a request states no value in the member: stated with a value of zero length, and
/// not stated at all.
const STATES_NO_TOKEN: [(&str, Option<&str>); 2] =
    [("stating it empty", Some("")), ("omitting it", None)];

/// One row: a bus create that is well formed in every respect except the token, described by
/// what it carries BESIDE the token.
struct BusRow {
    carries: &'static str,
    name: String,
    description: Option<String>,
    tags: Option<HashMap<String, String>>,
    retention: Option<i32>,
}

impl BusRow {
    /// The request this row sends, with `token` as the caller stated it.
    fn request(&self, token: Option<&str>) -> CreateEventBusInput {
        CreateEventBusInput {
            name: self.name.clone(),
            description: self.description.clone(),
            tags: self.tags.clone(),
            storage_configuration: self.retention.map(|days| StorageConfiguration {
                retention_period_in_days: Some(days),
            }),
            client_token: token.map(str::to_string),
            ..Default::default()
        }
    }
}

/// The rows, spanning the payload a bus create can carry and the published bounds of the name
/// grammar.
fn bus_rows() -> Vec<BusRow> {
    vec![
        BusRow {
            carries: "nothing but the name the model requires",
            name: "plain-create".to_string(),
            description: None,
            tags: None,
            retention: None,
        },
        BusRow {
            carries: "a description",
            name: "described-create".to_string(),
            description: Some("a bus the create described".to_string()),
            tags: None,
            retention: None,
        },
        BusRow {
            carries: "tags",
            name: "tagged-create".to_string(),
            description: None,
            tags: Some(HashMap::from([("owner".to_string(), "orders".to_string())])),
            retention: None,
        },
        BusRow {
            carries: "a storage configuration at the published retention floor",
            name: "floor-retention-create".to_string(),
            description: None,
            tags: None,
            retention: Some(RETENTION_FLOOR),
        },
        BusRow {
            carries: "a storage configuration at the published retention ceiling",
            name: "ceiling-retention-create".to_string(),
            description: None,
            tags: None,
            retention: Some(RETENTION_CEILING),
        },
        BusRow {
            carries: "the shortest name the grammar admits",
            name: "a".to_string(),
            description: None,
            tags: None,
            retention: None,
        },
        BusRow {
            carries: "a name of exactly the published length maximum",
            name: "n".repeat(EVENT_BUS_NAME_MAX),
            description: None,
            tags: None,
            retention: None,
        },
        BusRow {
            carries: "a name carrying every punctuation character the grammar allows",
            name: "a.b-c_d".to_string(),
            description: None,
            tags: None,
            retention: None,
        },
    ]
}

/// Every bus create that states no value in the member is refused for that member, whatever
/// else it carries, and none of them minted a bus.
#[tokio::test]
async fn a_bus_create_stating_no_client_token_is_refused_whatever_else_it_carries() {
    let wire = Wire::new();

    for row in bus_rows() {
        for (how, token) in STATES_NO_TOKEN {
            let case = format!("a bus create carrying {} and {how}", row.carries);
            let (status, body) = wire
                .call::<CreateEventBus<InMemoryEngine>>(&row.request(token))
                .await;
            assert_refused(
                &case,
                status,
                &body,
                INVALID_INPUT_STATUS,
                INVALID_INPUT_EXCEPTION,
                Some(CLIENT_TOKEN_REQUIRED),
            );
        }
    }

    // A refusal decided from the request alone writes nothing: not one of the names those
    // creates asked for is in the store.
    let case = "what the refused creates left behind";
    let held = bus_names(&wire, case).await;
    for row in bus_rows() {
        assert!(
            !held.contains(&row.name),
            "case {case:?}: the create carrying {} must mint no bus, got {held:?}",
            row.carries
        );
    }
}

/// The complement, on the very same requests: each one stating a usable token is served, and
/// the bus it minted reads back through `DescribeEventBus` carrying what the request asked for
/// — so the refusal above was about the token and nothing else, and the name a refused create
/// named was still free.
#[tokio::test]
async fn the_same_bus_create_stating_a_token_is_served_and_reads_back() {
    let wire = Wire::new();

    for row in bus_rows() {
        let case = format!("a bus create carrying {} and a usable token", row.carries);
        let token = fresh_client_token();
        let created = wire
            .ok::<CreateEventBus<InMemoryEngine>>(&case, &row.request(Some(&token)))
            .await;
        let arn = created.event_bus_arn.clone().unwrap_or_else(|| {
            panic!("case {case:?}: expected a minted EventBusArn, got {created:?}")
        });

        let read = wire
            .ok::<DescribeEventBus<InMemoryEngine>>(
                &case,
                &DescribeEventBusInput {
                    event_bus_arn: arn.clone(),
                },
            )
            .await;
        assert_eq!(
            read.name.as_ref(),
            Some(&row.name),
            "case {case:?}: the stored bus must carry the name the create asked for, got {:?}",
            read.name
        );
        if let Some(asked) = row.description.as_ref() {
            assert_eq!(
                read.description.as_ref(),
                Some(asked),
                "case {case:?}: the stored bus must carry the description the create asked for, \
                 got {:?}",
                read.description
            );
        }
        if let Some(asked) = row.retention {
            let reported = read
                .storage_configuration
                .as_ref()
                .and_then(|storage| storage.retention_period_in_days);
            assert_eq!(
                reported,
                Some(asked),
                "case {case:?}: the stored bus must carry the retention period the create asked \
                 for, got {reported:?}"
            );
        }
    }
}

/// The same rule on the two creates that name an event bus, over the payload each can carry
/// beside the token: the request is refused for its own parameter even though the bus it names
/// is there and active, and neither resource is written.
#[tokio::test]
async fn a_create_on_a_live_bus_stating_no_client_token_is_refused_and_writes_nothing() {
    let wire = Wire::new();
    let bus = wire
        .active_bus("the bus the creates address", "token-required-host-bus")
        .await;

    for (how, token) in STATES_NO_TOKEN {
        for (carries, description) in [
            ("nothing but the members the model requires", None),
            ("a description", Some("a resource the create described")),
        ] {
            let case = format!("an event-source create carrying {carries} and {how}");
            let mut input = create_source("token-required-source", &bus, token);
            input.description = description.map(str::to_string);
            let (status, body) = wire.call::<CreateEventSource<InMemoryEngine>>(&input).await;
            assert_refused(
                &case,
                status,
                &body,
                INVALID_INPUT_STATUS,
                INVALID_INPUT_EXCEPTION,
                Some(CLIENT_TOKEN_REQUIRED),
            );

            let case = format!("a subscriber create carrying {carries} and {how}");
            let mut input = create_subscriber("token-required-subscriber", &bus, token);
            input.description = description.map(str::to_string);
            let (status, body) = wire.call::<CreateSubscriber<InMemoryEngine>>(&input).await;
            assert_refused(
                &case,
                status,
                &body,
                INVALID_INPUT_STATUS,
                INVALID_INPUT_EXCEPTION,
                Some(CLIENT_TOKEN_REQUIRED),
            );
        }
    }

    let case = "what the refused creates left behind";
    let sources = source_names(&wire, case, &bus).await;
    assert!(
        sources.is_empty(),
        "case {case:?}: a create refused for its token must mint no event source, got {sources:?}"
    );
    let subscribers = subscriber_names(&wire, case, &bus).await;
    assert!(
        subscribers.is_empty(),
        "case {case:?}: a create refused for its token must mint no subscriber, got \
         {subscribers:?}"
    );

    // And the complement on the same bus: the same creates stating a usable token are served,
    // and each resource reads back through its own Describe.
    let case = "an event-source create stating a usable token";
    let created = wire
        .ok::<CreateEventSource<InMemoryEngine>>(
            case,
            &create_source(
                "token-required-source",
                &bus,
                Some(&fresh_client_token()),
            ),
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

    let case = "a subscriber create stating a usable token";
    let created = wire
        .ok::<CreateSubscriber<InMemoryEngine>>(
            case,
            &create_subscriber(
                "token-required-subscriber",
                &bus,
                Some(&fresh_client_token()),
            ),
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
