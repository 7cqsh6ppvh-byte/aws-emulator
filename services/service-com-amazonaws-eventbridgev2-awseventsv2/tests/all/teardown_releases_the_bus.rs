// SPDX-License-Identifier: CC0-1.0

//! What a teardown that removes a bus's children leaves the bus deletable as.
//!
//! RULE: the in-use gate of `DeleteEventBus` is scoped to the children that are
//! STILL THERE and still delivering — the model documents the refusal as "an
//! event bus with subscribers or event sources cannot be deleted until they are
//! deleted" — so a child a caller has deleted, or revoked, no longer holds its
//! bus: while one that is neither is attached the delete answers
//! `ResourceInUseException` (409) and leaves the bus `ACTIVE`, and as soon as the
//! last one is released THE SAME delete is accepted (200), after which the bus
//! moves to `DELETING` and disappears, so `DescribeEventBus` on that ARN ends at
//! `ResourceNotFoundException` (404) and a repeat of the delete is refused the
//! same way.
//!
//! That is the documented teardown order — remove the children, then the bus —
//! and the whole chain is asserted here, because a gate that counted children
//! the service had already removed would hold a released bus shut forever: the
//! 409 would never clear and the 404-after-delete branch of every read path
//! would be unreachable.
//!
//! The rows span what the rule generalises over rather than one recorded
//! teardown: WHICH kind of child held the bus (a subscriber, an event source,
//! one of each, several of both), HOW MANY held it at once (none, one, two,
//! four), and HOW each one stops holding it (deleted, or revoked and left in
//! place) — the two remedies the refusal itself names. The refusal's whole
//! `Message` is pinned character for character for both relations, so a build
//! that refused for a differently scoped reason could not word it this way.
//!
//! Nothing here waits on the wall clock: every wait is for a CONDITION the
//! emulator owes — a bus reporting `ACTIVE`, and a deleted bus having
//! disappeared — polled under a generous deadline, and the only states a bus on
//! its way out is allowed to report while that poll runs are asserted on each
//! pass.

use std::time::Instant;

use aws_smithy_schema::codec::Codec;
use aws_smithy_schema_server::CborCodec;
use engine::InMemoryEngine;
use smithy_server_runtime::DeserializableStruct;

use service_com_amazonaws_eventbridgev2_awseventsv2 as eventsv2;

use eventsv2::ops::create_event_source::CreateEventSource;
use eventsv2::ops::create_subscriber::CreateSubscriber;
use eventsv2::ops::delete_event_bus::DeleteEventBus;
use eventsv2::ops::delete_event_source::DeleteEventSource;
use eventsv2::ops::delete_subscriber::DeleteSubscriber;
use eventsv2::ops::describe_event_bus::DescribeEventBus;
use eventsv2::ops::revoke_resource::RevokeResource;
use eventsv2::ops::types::{
    AwsServiceEventsSourceConfiguration, CreateEventSourceInput, CreateSubscriberInput,
    DeleteEventBusInput, DeleteEventSourceInput, DeleteSubscriberInput, DescribeEventBusInput,
    DescribeEventBusOutput, EventSourceConfiguration, InvokeConfiguration, RevokeResourceInput,
};

// The suites of this crate share one wire harness, the region they sign for and
// the bounds a poll of a condition the emulator owes waits under, so this suite
// states none of its own.
use crate::modelled_input_refusal::{
    refusal, rendered, Wire, POLL_DEADLINE, POLL_INTERVAL, RESOURCE_NOT_FOUND_EXCEPTION,
};

/// The error shape a delete of a bus something still holds answers with.
const RESOURCE_IN_USE_EXCEPTION: &str = "ResourceInUseException";

/// The whole `Message` of that refusal while a subscriber nobody has revoked is
/// attached, written out here rather than read from the service, so this suite
/// pins the text instead of restating whatever the service carries.
const SUBSCRIBERS_IN_USE_MESSAGE: &str = "The event bus cannot be deleted because it has \
     one or more subscribers that are not revoked. Delete or revoke them and retry.";

/// The same refusal worded for the other relation the documentation names beside
/// it: an event source nobody has revoked is still forwarding onto the bus.
const EVENT_SOURCES_IN_USE_MESSAGE: &str = "The event bus cannot be deleted because it has \
     one or more event sources that are not revoked. Delete or revoke them and retry.";

/// The role a subscriber's `InvokeConfiguration` names, of the modelled `RoleArn`
/// shape.
const ROLE_ARN: &str = "arn:aws:iam::000000000000:role/teardown-delivery";

/// The target a subscriber invokes. Nothing is published below — every
/// subscriber here starts at the end of an empty log — so it only has to be a
/// well-formed `TargetResourceArn`.
const TARGET_ARN: &str = "arn:aws:sqs:us-west-2:000000000000:teardown-target";

/// The service an `AwsServiceEventsConfiguration` forwards from, of the form the
/// modelled `@pattern ^aws\.[a-z0-9\-]+$` admits.
const AWS_SERVICE: &str = "aws.s3";

/// Which kind of child holds a bus: the two the in-use refusal names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Child {
    Subscriber,
    EventSource,
}

/// How one child stops holding its bus — the two remedies the refusal itself
/// names ("Delete or revoke them and retry").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Release {
    /// The child is removed, so its ARN resolves to nothing afterwards.
    Delete,
    /// The child stays stored and readable, and delivers nothing.
    Revoke,
}

/// One bus, the children created on it, and how each stops holding it.
struct Row {
    case: &'static str,
    bus: &'static str,
    children: Vec<(Child, Release)>,
}

/// The table: the kinds of child, the counts, and both remedies.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a bus no child ever held",
            bus: "teardown-bare",
            children: vec![],
        },
        Row {
            case: "one subscriber, deleted",
            bus: "teardown-one-subscriber",
            children: vec![(Child::Subscriber, Release::Delete)],
        },
        Row {
            case: "one event source, deleted",
            bus: "teardown-one-source",
            children: vec![(Child::EventSource, Release::Delete)],
        },
        Row {
            case: "a subscriber and an event source, both deleted",
            bus: "teardown-both-deleted",
            children: vec![
                (Child::Subscriber, Release::Delete),
                (Child::EventSource, Release::Delete),
            ],
        },
        Row {
            case: "a subscriber and an event source, both revoked and left in place",
            bus: "teardown-both-revoked",
            children: vec![
                (Child::Subscriber, Release::Revoke),
                (Child::EventSource, Release::Revoke),
            ],
        },
        Row {
            case: "two subscribers and two event sources, released one at a time",
            bus: "teardown-four-children",
            children: vec![
                (Child::Subscriber, Release::Delete),
                (Child::Subscriber, Release::Revoke),
                (Child::EventSource, Release::Delete),
                (Child::EventSource, Release::Revoke),
            ],
        },
    ]
}

/// A `CreateSubscriberInput` for a subscriber called `name` on `bus`.
fn create_subscriber(bus: &str, name: &str) -> CreateSubscriberInput {
    CreateSubscriberInput {
        name: name.to_string(),
        event_bus_arn: bus.to_string(),
        invoke_configuration: InvokeConfiguration {
            role_arn: ROLE_ARN.to_string(),
            target_arn: TARGET_ARN.to_string(),
            ..Default::default()
        },
        client_token: Some(format!("{name}-token")),
        ..Default::default()
    }
}

/// A `CreateEventSourceInput` for a service event source called `name` on `bus`.
fn create_event_source(bus: &str, name: &str) -> CreateEventSourceInput {
    CreateEventSourceInput {
        name: name.to_string(),
        event_bus_arn: bus.to_string(),
        configuration: EventSourceConfiguration::AwsServiceEventsConfiguration(
            AwsServiceEventsSourceConfiguration {
                aws_service: AWS_SERVICE.to_string(),
                pattern: None,
                on_failure_configuration: None,
            },
        ),
        description: None,
        tags: None,
        client_token: Some(format!("{name}-token")),
    }
}

/// Create the child `kind` on `bus` and hand back its own ARN.
async fn create_child(wire: &Wire, case: &str, bus: &str, kind: Child, name: &str) -> String {
    match kind {
        Child::Subscriber => wire
            .ok::<CreateSubscriber<InMemoryEngine>>(case, &create_subscriber(bus, name))
            .await
            .subscriber_arn
            .unwrap_or_else(|| panic!("case {case:?}: CreateSubscriber reported no SubscriberArn")),
        Child::EventSource => wire
            .ok::<CreateEventSource<InMemoryEngine>>(case, &create_event_source(bus, name))
            .await
            .event_source_arn
            .unwrap_or_else(|| {
                panic!("case {case:?}: CreateEventSource reported no EventSourceArn")
            }),
    }
}

/// Release one child the way `release` names, requiring the call to succeed.
async fn release_child(wire: &Wire, case: &str, kind: Child, arn: &str, release: Release) {
    let (operation, status, body) = match (release, kind) {
        (Release::Revoke, _) => {
            let (status, body) = wire
                .call::<RevokeResource<InMemoryEngine>>(&RevokeResourceInput {
                    arn: arn.to_string(),
                })
                .await;
            ("RevokeResource", status, body)
        }
        (Release::Delete, Child::Subscriber) => {
            let (status, body) = wire
                .call::<DeleteSubscriber<InMemoryEngine>>(&DeleteSubscriberInput {
                    subscriber_arn: arn.to_string(),
                })
                .await;
            ("DeleteSubscriber", status, body)
        }
        (Release::Delete, Child::EventSource) => {
            let (status, body) = wire
                .call::<DeleteEventSource<InMemoryEngine>>(&DeleteEventSourceInput {
                    event_source_arn: arn.to_string(),
                })
                .await;
            ("DeleteEventSource", status, body)
        }
    };
    assert_eq!(
        status,
        200,
        "case {case:?}: {operation} on {arn} must answer 200, got {status} with {:?}",
        rendered(&body)
    );
}

/// A delete of `bus` that must be refused as in use, asserting the status, the
/// error shape, the whole wording, and that the refusal left the bus `ACTIVE`
/// rather than part-way out.
async fn assert_in_use(wire: &Wire, case: &str, bus: &str, expected_message: &str) {
    let (status, body) = wire
        .call::<DeleteEventBus<InMemoryEngine>>(&DeleteEventBusInput {
            event_bus_arn: bus.to_string(),
        })
        .await;
    assert_eq!(
        status,
        409,
        "case {case:?}: DeleteEventBus must answer 409 while a child holds the bus, got \
         {status} with {:?}",
        rendered(&body)
    );
    let (code, message) = refusal(case, &body);
    assert_eq!(
        code, RESOURCE_IN_USE_EXCEPTION,
        "case {case:?}: expected {RESOURCE_IN_USE_EXCEPTION}, got {code:?} with {message:?}"
    );
    assert_eq!(
        message, expected_message,
        "case {case:?}: expected the fixed message {expected_message:?}, got {message:?}"
    );

    let reported = wire
        .ok::<DescribeEventBus<InMemoryEngine>>(
            case,
            &DescribeEventBusInput {
                event_bus_arn: bus.to_string(),
            },
        )
        .await
        .state;
    assert_eq!(
        reported.as_deref(),
        Some("ACTIVE"),
        "case {case:?}: a refused delete must leave the bus ACTIVE, got {reported:?}"
    );
}

/// RULE: a bus whose children have all been deleted or revoked is deletable, and
/// the accepted delete really removes it — the bus reports nothing but `DELETING`
/// on its way out and then stops resolving at all.
#[tokio::test]
async fn releasing_every_child_makes_the_bus_deletable_and_then_unreadable() {
    let wire = Wire::new();

    for row in rows() {
        let bus = wire.active_bus(row.case, row.bus).await;

        let mut attached = Vec::new();
        for (index, (kind, release)) in row.children.iter().enumerate() {
            let name = format!("{}-child-{index}", row.bus);
            let arn = create_child(&wire, row.case, &bus, *kind, &name).await;
            attached.push((*kind, *release, arn));
        }

        // Each pass measures the bus as in use and then releases ONE child, so
        // every count from "all of them" down to "one left" is measured, and the
        // refusal is read for whichever relation still holds the bus.
        for (index, (kind, release, arn)) in attached.iter().enumerate() {
            let remaining = &attached[index..];
            let expected_message = if remaining
                .iter()
                .any(|(kind, _, _)| *kind == Child::Subscriber)
            {
                SUBSCRIBERS_IN_USE_MESSAGE
            } else {
                EVENT_SOURCES_IN_USE_MESSAGE
            };
            let case = format!("{}, {} still attached", row.case, remaining.len());
            assert_in_use(&wire, &case, &bus, expected_message).await;
            release_child(&wire, &case, *kind, arn, *release).await;
        }

        // Nothing holds the bus any more, so the very same delete is accepted.
        let (status, body) = wire
            .call::<DeleteEventBus<InMemoryEngine>>(&DeleteEventBusInput {
                event_bus_arn: bus.clone(),
            })
            .await;
        assert_eq!(
            status,
            200,
            "case {:?}: DeleteEventBus must answer 200 once nothing holds the bus, got {status} \
             with {:?}",
            row.case,
            rendered(&body)
        );
        assert!(
            !body.is_empty(),
            "case {:?}: the empty output still serializes as an empty CBOR map",
            row.case
        );

        // Deletion is asynchronous, so the bus is DELETING first and gone after:
        // poll for the CONDITION — the ARN no longer resolving — and assert on
        // each pass that the only state a bus on its way out reports is DELETING.
        let deadline = Instant::now() + POLL_DEADLINE;
        loop {
            let (status, body) = wire
                .call::<DescribeEventBus<InMemoryEngine>>(&DescribeEventBusInput {
                    event_bus_arn: bus.clone(),
                })
                .await;
            if status != 200 {
                let (code, _) = refusal(row.case, &body);
                assert_eq!(
                    (status, code.as_str()),
                    (404, RESOURCE_NOT_FOUND_EXCEPTION),
                    "case {:?}: a deleted bus must read as ResourceNotFoundException (404), got \
                     {status} with {code:?}",
                    row.case
                );
                break;
            }
            let reported = decoded_bus(row.case, &body).state;
            assert_eq!(
                reported.as_deref(),
                Some("DELETING"),
                "case {:?}: an accepted delete must report DELETING until the bus is gone, got \
                 {reported:?}",
                row.case
            );
            assert!(
                Instant::now() < deadline,
                "case {:?}: the deleted bus {bus} never stopped resolving",
                row.case
            );
            tokio::time::sleep(POLL_INTERVAL).await;
        }

        // The bus is gone for good: a repeat of the delete has nothing to delete.
        let (status, body) = wire
            .call::<DeleteEventBus<InMemoryEngine>>(&DeleteEventBusInput {
                event_bus_arn: bus.clone(),
            })
            .await;
        assert_eq!(
            status,
            404,
            "case {:?}: a delete of a bus that has disappeared must answer 404, got {status} \
             with {:?}",
            row.case,
            rendered(&body)
        );
        let (code, _) = refusal(row.case, &body);
        assert_eq!(
            code, RESOURCE_NOT_FOUND_EXCEPTION,
            "case {:?}: expected {RESOURCE_NOT_FOUND_EXCEPTION}, got {code:?}",
            row.case
        );
    }
}

/// One `DescribeEventBus` body decoded as its modelled output, so a poll that has
/// already read the response does not have to read the bus a second time — and
/// cannot see a different pass's answer.
fn decoded_bus(case: &str, body: &[u8]) -> DescribeEventBusOutput {
    let codec = CborCodec::default();
    let mut deserializer = codec.create_deserializer(body);
    DescribeEventBusOutput::deserialize(&mut deserializer).unwrap_or_else(|error| {
        panic!(
            "case {case:?}: DescribeEventBus's body must decode as its modelled output, got \
             {error:?}"
        )
    })
}
