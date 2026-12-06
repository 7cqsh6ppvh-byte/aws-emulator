// SPDX-License-Identifier: CC0-1.0

//! How this service words the refusal of an operation the event bus's lifecycle
//! state does not allow.
//!
//! RULE: an operation refused because the bus it addresses is in a state that
//! operation is not served in answers `InvalidStateException` (HTTP 409) whose
//! `Message` is that error class's FIXED sentence — the operations the guard
//! covers, then the states they are served in, as
//! `EventBus is in invalid state for <group>. Must be in one of [<states>]` —
//! and carries no value of the request or of the stored bus: not the ARN that
//! was addressed, not the bus's name or id, and not the state it is actually in.
//!
//! The suite drives that rule over a TABLE: every operation of this service that
//! guards on a bus's state, against buses that differ in name, in id and in the
//! state they are in, and (for the publishes) over request batches that differ
//! in size and in whether their entries would have been accepted. One recorded
//! call is one row of it.
//!
//! The second test pins the other half of the sentence: the permitted list a
//! client reads out of the message is exactly the set the guard admits, so
//! waiting for one of those states is what gets a publish served.

use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use engine::InMemoryEngine;
use smithy_server_runtime::{
    EmbeddedEmulator, MultiServiceRouter, Operation, OperationContext, OperationError,
};

use eventsv2::ops::create_event_bus::CreateEventBus;
use eventsv2::ops::create_event_source::{CreateEventSource, CreateEventSourceErrorModeled};
use eventsv2::ops::create_subscriber::{CreateSubscriber, CreateSubscriberErrorModeled};
use eventsv2::ops::describe_event_bus::DescribeEventBus;
use eventsv2::ops::put_events::{PutEvents, PutEventsErrorModeled};
use eventsv2::ops::put_raw_events::{PutRawEvents, PutRawEventsErrorModeled};
use eventsv2::ops::types::{
    AwsServiceEventsSourceConfiguration, CreateEventBusInput, CreateEventSourceInput,
    CreateSubscriberInput, DescribeEventBusInput, DescribeEventBusOutput, EventSourceConfiguration,
    InvokeConfiguration, PutEventsInput, PutEventsRequestEntry, PutRawEventsInput,
    PutRawEventsRequestEntry, PutRawEventsSystemMetadata, UpdateEventBusInput,
};
use eventsv2::ops::update_event_bus::{UpdateEventBus, UpdateEventBusErrorModeled};
use eventsv2::scaffolded::Scaffolded;
use eventsv2::state::BusLifecycleState;
use service_com_amazonaws_eventbridgev2_awseventsv2 as eventsv2;

use crate::modelled_input_refusal::with_client_token;

/// The account segment every emulated ARN carries.
const ACCOUNT: &str = "000000000000";

/// The region the harness signs for, which is the region the minted ARNs carry.
const REGION: &str = "us-west-2";

/// How long a poll for a lifecycle transition keeps looking. Far above the
/// service's own span, so a loaded host does not turn a waiting test into a
/// failing one; the loop stops as soon as the condition holds.
const POLL_DEADLINE: Duration = Duration::from_secs(60);

/// How long the poll loop waits before looking again.
const POLL_INTERVAL: Duration = Duration::from_millis(20);

// ---------------------------------------------------------------------------
// What the refusal must say
// ---------------------------------------------------------------------------

/// The whole `Message` of the refusal of a publish onto a bus outside the states
/// a publish is served in: the publish group, and the three operational states
/// `BusState` documents (`ACTIVE` "fully operational and can accept events",
/// `UPDATING` "update is in progress" and `UPDATE_FAILED` where "the bus remains
/// operational with its previous configuration").
const PUBLISH_REFUSAL: &str = "EventBus is in invalid state for PutEventsPutRawEvents. \
                               Must be in one of [ACTIVE, UPDATING, UPDATE_FAILED]";

/// The whole `Message` of the refusal of an operation that needs a fully
/// operational bus, which is its own one-operation group.
fn operational_refusal(operation: &str) -> String {
    format!("EventBus is in invalid state for {operation}. Must be in one of [ACTIVE]")
}

/// What one operation of the table owes when the bus is in no state for it.
fn expected_refusal(operation: &str) -> String {
    match operation {
        "PutEvents" | "PutRawEvents" => PUBLISH_REFUSAL.to_string(),
        other => operational_refusal(other),
    }
}

// ---------------------------------------------------------------------------
// The harness
// ---------------------------------------------------------------------------

/// A SigV4 `Authorization` header naming `region` and this service's signing
/// name, which is how a request names the region it addresses.
fn authorization(region: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDTESTONLY/20260101/{region}/events/aws4_request, \
         SignedHeaders=host;x-amz-date, Signature=0000"
    )
}

/// The request metadata of a call signed for [`REGION`].
fn parts() -> http::request::Parts {
    let (parts, ()) = http::Request::builder()
        .method("POST")
        .uri("/service/AWSEventsV2/operation/PutEvents")
        .header("authorization", authorization(REGION))
        .header("content-type", "application/cbor")
        .body(())
        .expect("the harness request is well formed")
        .into_parts();
    parts
}

/// One emulator over one shared engine, with a request context every typed call
/// reuses.
struct Harness {
    engine: Arc<InMemoryEngine>,
    definition: eventsv2::ServiceDefinition<InMemoryEngine>,
    callback: EmbeddedEmulator,
    parts: http::request::Parts,
}

impl Harness {
    fn new() -> Self {
        let engine: Arc<InMemoryEngine> = Arc::new(InMemoryEngine::new());
        let definition = eventsv2::ServiceDefinition::new(Arc::clone(&engine));
        let mut router = MultiServiceRouter::new();
        router.set_request_authentication(false);
        let callback = EmbeddedEmulator::from_router(router);
        Self {
            engine,
            definition,
            callback,
            parts: parts(),
        }
    }

    fn ctx(&self) -> OperationContext<'_> {
        OperationContext::new(&self.parts, self.definition.identity(), self.callback.clone())
    }

    async fn describe(&self, arn: &str) -> DescribeEventBusOutput {
        DescribeEventBus::new(Arc::clone(&self.engine))
            .handle(
                DescribeEventBusInput {
                    event_bus_arn: arn.to_string(),
                },
                &self.ctx(),
            )
            .await
            .unwrap_or_else(|e| panic!("DescribeEventBus must answer for {arn}, got {e:?}"))
    }

    /// A bus that has finished provisioning, so it accepts events.
    ///
    /// Waits for the CONDITION — the reported `State` — rather than for a
    /// duration: the transition is asynchronous, so the loop looks again until
    /// the bus is ACTIVE or [`POLL_DEADLINE`] passes.
    async fn active_bus(&self, name: &str) -> String {
        let created = CreateEventBus::new(Arc::clone(&self.engine))
            .handle(
                with_client_token(CreateEventBusInput {
                    name: name.to_string(),
                    ..Default::default()
                }),
                &self.ctx(),
            )
            .await
            .unwrap_or_else(|e| panic!("case {name:?}: CreateEventBus must succeed, got {e:?}"));
        let arn = created
            .event_bus_arn
            .unwrap_or_else(|| panic!("case {name:?}: CreateEventBus must report an EventBusArn"));
        let deadline = Instant::now() + POLL_DEADLINE;
        loop {
            let state = self.describe(&arn).await.state;
            if state.as_deref() == Some("ACTIVE") {
                return arn;
            }
            assert!(
                Instant::now() < deadline,
                "case {name:?}: the bus never reached ACTIVE, last reported {state:?}"
            );
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    }

    /// Put the stored bus into `state`, with its next transition pushed far
    /// enough ahead that nothing settles it while the row runs.
    ///
    /// The state is ARRANGED rather than raced against the provisioning or
    /// deletion span: what the handlers must refuse is the STATE, and a row that
    /// waited for one of those spans to be in flight would depend on how fast
    /// the host runs.
    fn arrange_state(&self, case: &str, arn: &str, state: BusLifecycleState) {
        let far_ahead = SystemTime::now()
            .checked_add(Duration::from_secs(3600))
            .expect("an hour ahead of the clock is representable");
        let store = eventsv2::state::service_state(&*self.engine).expect("the store is on this engine");
        let mut held = store.lock();
        let bus = held
            .event_buses
            .get_mut(arn)
            .unwrap_or_else(|| panic!("case {case:?}: the bus must be stored"));
        bus.state = state;
        bus.transition_due_at = Some(far_ahead);
    }
}

/// One `PutEvents` entry.
fn entry(source: &str, detail_type: &str, detail: Option<&str>) -> PutEventsRequestEntry {
    PutEventsRequestEntry {
        source: source.to_string(),
        detail_type: detail_type.to_string(),
        detail: detail.map(str::to_string),
        ..Default::default()
    }
}

/// One `PutRawEvents` entry carrying `content_type` and `data`.
fn raw_entry(content_type: &str, data: &[u8]) -> PutRawEventsRequestEntry {
    PutRawEventsRequestEntry {
        data: data.to_vec(),
        metadata: None,
        system_metadata: PutRawEventsSystemMetadata {
            content_type: content_type.to_string(),
            ..Default::default()
        },
    }
}

/// How many entries each publish row of the table carries, and whether the
/// entries themselves are ones the service would have accepted: the whole call
/// is refused for the bus's state either way, so neither the batch's size nor
/// its contents may reach the message.
#[derive(Debug, Clone, Copy)]
struct Batch {
    size: usize,
    /// `false` for a batch whose every entry also breaks a constraint of its own
    /// members (a service-reserved `Source`, a `Detail` that is no JSON object).
    acceptable_entries: bool,
}

impl Batch {
    fn structured(self) -> Vec<PutEventsRequestEntry> {
        (0..self.size)
            .map(|i| {
                if self.acceptable_entries {
                    entry("demo.app", &format!("Type{i}"), Some(&format!("{{\"i\":{i}}}")))
                } else {
                    entry("aws.ec2", &format!("Type{i}"), Some("not json"))
                }
            })
            .collect()
    }

    fn raw(self) -> Vec<PutRawEventsRequestEntry> {
        (0..self.size)
            .map(|i| {
                if self.acceptable_entries {
                    raw_entry("application/json", format!("{{\"i\":{i}}}").as_bytes())
                } else {
                    raw_entry("application/json", b"not json")
                }
            })
            .collect()
    }
}

/// Every operation of this service that guards on the bus's state, answered for
/// the bus `arn`: the operation's name and the `Message` it refused with, having
/// first asserted the error class and its HTTP status.
async fn refusal_messages(
    harness: &Harness,
    case: &str,
    arn: &str,
    batch: Batch,
) -> Vec<(&'static str, String)> {
    let mut messages = Vec::new();

    let error = PutEvents::new(Arc::clone(&harness.engine))
        .handle(
            PutEventsInput {
                event_bus_arn: arn.to_string(),
                entries: batch.structured(),
                ..Default::default()
            },
            &harness.ctx(),
        )
        .await
        .err()
        .unwrap_or_else(|| panic!("case {case:?}: PutEvents must be refused"));
    assert_invalid_state(case, "PutEvents", &error);
    messages.push((
        "PutEvents",
        match error {
            Scaffolded::Modeled(PutEventsErrorModeled::InvalidStateException(invalid)) => {
                invalid.message.unwrap_or_default()
            }
            other => panic!("case {case:?}: PutEvents answered {other:?}"),
        },
    ));

    let error = PutRawEvents::new(Arc::clone(&harness.engine))
        .handle(
            PutRawEventsInput {
                event_bus_arn: arn.to_string(),
                entries: batch.raw(),
                ..Default::default()
            },
            &harness.ctx(),
        )
        .await
        .err()
        .unwrap_or_else(|| panic!("case {case:?}: PutRawEvents must be refused"));
    assert_invalid_state(case, "PutRawEvents", &error);
    messages.push((
        "PutRawEvents",
        match error {
            Scaffolded::Modeled(PutRawEventsErrorModeled::InvalidStateException(invalid)) => {
                invalid.message.unwrap_or_default()
            }
            other => panic!("case {case:?}: PutRawEvents answered {other:?}"),
        },
    ));

    let error = UpdateEventBus::new(Arc::clone(&harness.engine))
        .handle(
            UpdateEventBusInput {
                event_bus_arn: arn.to_string(),
                description: Some(format!("while {case}")),
                ..Default::default()
            },
            &harness.ctx(),
        )
        .await
        .err()
        .unwrap_or_else(|| panic!("case {case:?}: UpdateEventBus must be refused"));
    assert_invalid_state(case, "UpdateEventBus", &error);
    messages.push((
        "UpdateEventBus",
        match error {
            Scaffolded::Modeled(UpdateEventBusErrorModeled::InvalidStateException(invalid)) => {
                invalid.message.unwrap_or_default()
            }
            other => panic!("case {case:?}: UpdateEventBus answered {other:?}"),
        },
    ));

    let error = CreateEventSource::new(Arc::clone(&harness.engine))
        .handle(
            with_client_token(CreateEventSourceInput {
                name: "guarded-source".to_string(),
                event_bus_arn: arn.to_string(),
                configuration: EventSourceConfiguration::AwsServiceEventsConfiguration(
                    AwsServiceEventsSourceConfiguration {
                        aws_service: "aws.s3".to_string(),
                        pattern: None,
                        on_failure_configuration: None,
                    },
                ),
                description: None,
                tags: None,
                client_token: None,
            }),
            &harness.ctx(),
        )
        .await
        .err()
        .unwrap_or_else(|| panic!("case {case:?}: CreateEventSource must be refused"));
    assert_invalid_state(case, "CreateEventSource", &error);
    messages.push((
        "CreateEventSource",
        match error {
            Scaffolded::Modeled(CreateEventSourceErrorModeled::InvalidStateException(invalid)) => {
                invalid.message.unwrap_or_default()
            }
            other => panic!("case {case:?}: CreateEventSource answered {other:?}"),
        },
    ));

    let error = CreateSubscriber::new(Arc::clone(&harness.engine))
        .handle(
            with_client_token(CreateSubscriberInput {
                name: "guarded-subscriber".to_string(),
                event_bus_arn: arn.to_string(),
                invoke_configuration: InvokeConfiguration {
                    role_arn: format!("arn:aws:iam::{ACCOUNT}:role/events-delivery"),
                    target_arn: format!("arn:aws:sqs:{REGION}:{ACCOUNT}:guarded-queue"),
                    ..Default::default()
                },
                ..Default::default()
            }),
            &harness.ctx(),
        )
        .await
        .err()
        .unwrap_or_else(|| panic!("case {case:?}: CreateSubscriber must be refused"));
    assert_invalid_state(case, "CreateSubscriber", &error);
    messages.push((
        "CreateSubscriber",
        match error {
            Scaffolded::Modeled(CreateSubscriberErrorModeled::InvalidStateException(invalid)) => {
                invalid.message.unwrap_or_default()
            }
            other => panic!("case {case:?}: CreateSubscriber answered {other:?}"),
        },
    ));

    messages
}

/// Every one of these refusals is the modelled 409 error class.
fn assert_invalid_state<E: OperationError>(case: &str, operation: &str, error: &E) {
    assert_eq!(
        error.shape_name(),
        "InvalidStateException",
        "case {case:?}: {operation} must answer InvalidStateException, got {:?}",
        error.shape_name()
    );
    assert_eq!(
        error.http_status(),
        409,
        "case {case:?}: {operation} must answer HTTP 409, got {}",
        error.http_status()
    );
}

// ---------------------------------------------------------------------------
// The rule
// ---------------------------------------------------------------------------

/// RULE: the refusal's `Message` is the error class's fixed sentence — the
/// operation group and the states it is served in — for every operation that
/// guards on a bus's state, whatever bus it was addressed at, whatever state
/// that bus is in and whatever the request carried.
#[tokio::test]
async fn a_bus_state_refusal_states_its_group_and_its_permitted_states() {
    let harness = Harness::new();

    // The rows differ in the bus (its name, and so its ARN and its minted id),
    // in the state that bus is in, and in the batch the publishes carry.
    // Each name is a value no sentence of this class could carry anyway, so the
    // "nothing of the bus is in the message" assertions below are about what the
    // service interpolated and not about an accidental substring.
    let buses = [
        ("a short name", "qx9"),
        ("a long dotted name", "bus.with-a_longer.name-7"),
    ];
    let states = [
        ("CREATING", BusLifecycleState::Creating),
        ("DELETING", BusLifecycleState::Deleting),
    ];
    let batches = [
        (
            "one acceptable entry",
            Batch {
                size: 1,
                acceptable_entries: true,
            },
        ),
        (
            "a full batch",
            Batch {
                size: 100,
                acceptable_entries: true,
            },
        ),
        (
            "entries that break their own members' constraints",
            Batch {
                size: 3,
                acceptable_entries: false,
            },
        ),
    ];

    for (bus_case, name) in buses {
        let arn = harness.active_bus(name).await;
        // The id segment the service minted for this bus, which no refusal may
        // name any more than the ARN itself.
        let bus_id = arn
            .rsplit('/')
            .next()
            .expect("an EventBusArn carries its id as its last segment")
            .to_string();
        for (state_case, state) in states {
            for (batch_case, batch) in batches {
                let case = format!("{bus_case}, {state_case}, {batch_case}");
                harness.arrange_state(&case, &arn, state);
                for (operation, message) in
                    refusal_messages(&harness, &case, &arn, batch).await
                {
                    assert_eq!(
                        message,
                        expected_refusal(operation),
                        "case {case:?}: {operation} must state the fixed sentence of the class, \
                         got {message:?}"
                    );
                    // Nothing of the request or of the stored bus is in it.
                    for (what, value) in [
                        ("the bus ARN", arn.as_str()),
                        ("the bus name", name),
                        ("the bus id", bus_id.as_str()),
                        ("the state the bus is in", state.wire_value()),
                    ] {
                        assert!(
                            !message.contains(value),
                            "case {case:?}: {operation}'s message must not carry {what} \
                             ({value:?}), got {message:?}"
                        );
                    }
                }
            }
        }
    }
}

/// RULE, the other half: the permitted list the message enumerates is exactly
/// the set the guard admits, so a client that waits for one of those states gets
/// its publish served — and one that reads any other state off a describe is
/// right to keep waiting.
#[tokio::test]
async fn the_permitted_states_are_the_states_a_publish_is_served_in() {
    let harness = Harness::new();
    let arn = harness.active_bus("permitted-states").await;

    // The permitted list as a CLIENT reads it: parsed out of the message the
    // service answered, not out of the service's own constant.
    harness.arrange_state("reading the list", &arn, BusLifecycleState::Creating);
    let message = refusal_messages(
        &harness,
        "reading the list",
        &arn,
        Batch {
            size: 1,
            acceptable_entries: true,
        },
    )
    .await
    .into_iter()
    .find(|(operation, _)| *operation == "PutEvents")
    .map(|(_, message)| message)
    .expect("PutEvents is one of the answered operations");
    let permitted: Vec<String> = message
        .split_once('[')
        .and_then(|(_, rest)| rest.split_once(']'))
        .map(|(list, _)| {
            list.split(',')
                .map(|state| state.trim().to_string())
                .collect()
        })
        .unwrap_or_else(|| panic!("the message must enumerate the permitted states, got {message:?}"));
    assert!(
        permitted.len() > 1,
        "the class names every permitted state, got {permitted:?}"
    );

    // Each lifecycle state this service puts a bus in, against that list: a
    // publish is served exactly when the state is one the message named.
    for (case, state) in [
        ("CREATING", BusLifecycleState::Creating),
        ("ACTIVE", BusLifecycleState::Active),
        ("DELETING", BusLifecycleState::Deleting),
    ] {
        harness.arrange_state(case, &arn, state);
        let reported = harness.describe(&arn).await.state;
        assert_eq!(
            reported.as_deref(),
            Some(state.wire_value()),
            "case {case:?}: the bus must report the state it is in, got {reported:?}"
        );
        let served = PutEvents::new(Arc::clone(&harness.engine))
            .handle(
                PutEventsInput {
                    event_bus_arn: arn.clone(),
                    entries: vec![entry("demo.app", "Demo", Some("{}"))],
                    ..Default::default()
                },
                &harness.ctx(),
            )
            .await;
        let expected_served = permitted.iter().any(|named| named == state.wire_value());
        assert_eq!(
            served.is_ok(),
            expected_served,
            "case {case:?}: the message names {permitted:?}, so a publish must {} here, got \
             {served:?}",
            if expected_served {
                "be served"
            } else {
                "be refused"
            }
        );
        if let Err(error) = served {
            assert_invalid_state(case, "PutEvents", &error);
            let answered = match error {
                Scaffolded::Modeled(PutEventsErrorModeled::InvalidStateException(invalid)) => {
                    invalid.message.unwrap_or_default()
                }
                other => panic!("case {case:?}: PutEvents answered {other:?}"),
            };
            assert_eq!(
                answered, PUBLISH_REFUSAL,
                "case {case:?}: every refusal of the class reads the same, got {answered:?}"
            );
        }
    }
}
