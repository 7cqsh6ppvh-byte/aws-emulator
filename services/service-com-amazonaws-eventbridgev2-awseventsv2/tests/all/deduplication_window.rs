// SPDX-License-Identifier: CC0-1.0

//! How long one `DeduplicationId` keeps suppressing a repeat of itself.
//!
//! RULE: a deduplication key suppresses a repeat only INSIDE its own
//! 300-second window, which starts at the publish that first carried it. Inside the window
//! a repeat is answered against the first event — `SuccessCode` `DEDUPLICATED` carrying
//! that event's `EventId` and `SequenceNumber`, and nothing is appended to the bus's log.
//! Once the window has elapsed the same key is no key the bus holds any more: the entry is
//! PUBLISHED, mints an `EventId` distinct from every earlier one and takes the next
//! `SequenceNumber`, and the log grows by it. `FailedEntryCount` is 0 throughout, because
//! neither answer is an entry error. The window is owed by the CLOCK — it passes whether
//! or not anybody calls — so nothing has to be published for a key to leave it.
//!
//! The rows span that class rather than one recorded wait: they differ along how much of
//! the window the key has already spent (none of it, a second, all but a second, exactly
//! all of it, and far past it), and the rule is driven over BOTH publish operations, which
//! index the same per-bus deduplication store.
//!
//! Nothing here waits on the wall clock: a window is crossed by back-dating the stored
//! first-publish instant of the key under test — the only thing a span is measured from —
//! so a case observes both sides of a 300-second window without a 300-second test. The one
//! wait is for a CONDITION (the bus reporting `ACTIVE`), polled under a generous deadline.

use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use engine::InMemoryEngine;
use smithy_server_runtime::{EmbeddedEmulator, MultiServiceRouter, Operation, OperationContext};

use eventsv2::ops::create_event_bus::CreateEventBus;
use eventsv2::ops::describe_event_bus::DescribeEventBus;
use eventsv2::ops::put_events::PutEvents;
use eventsv2::ops::put_raw_events::PutRawEvents;
use eventsv2::ops::types::{
    CreateEventBusInput, DescribeEventBusInput, PutEventsInput, PutEventsRequestEntry,
    PutEventsSystemMetadata, PutRawEventsInput, PutRawEventsRequestEntry,
    PutRawEventsSystemMetadata,
};
use service_com_amazonaws_eventbridgev2_awseventsv2 as eventsv2;

use crate::modelled_input_refusal::{fresh_client_token, POLL_DEADLINE, POLL_INTERVAL, REGION};

/// The window a deduplication key suppresses repeats inside, as the service holds it.
const DEDUPLICATION_WINDOW: Duration = eventsv2::state::DEDUPLICATION_WINDOW;

/// `SuccessCode::PUBLISHED` and `SuccessCode::DEDUPLICATED`, the two entries of the
/// modelled `SuccessCode`.
/// Source: `smithy_query(query="shape", shape="SuccessCode")`.
const PUBLISHED: &str = "PUBLISHED";
const DEDUPLICATED: &str = "DEDUPLICATED";

/// The `Source` and `DetailType` every structured publish below carries.
const SOURCE: &str = "dedup.window.suite";
const DETAIL_TYPE: &str = "WindowProbe";

/// The media type the raw publishes below declare for their bytes.
const CONTENT_TYPE: &str = "application/json";

// ---------------------------------------------------------------------------
// The harness
// ---------------------------------------------------------------------------

/// One emulator over one shared engine, with a request context every typed call reuses.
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
        let (parts, ()) = http::Request::builder()
            .method("POST")
            .uri("/service/AWSEventsV2/operation/PutEvents")
            .header(
                "authorization",
                format!(
                    "AWS4-HMAC-SHA256 Credential=AKIDTESTONLY/20260101/{REGION}/events/\
                     aws4_request, SignedHeaders=host;x-amz-date, Signature=0000"
                ),
            )
            .header("content-type", "application/cbor")
            .body(())
            .expect("the harness request is well formed")
            .into_parts();
        Self {
            engine,
            definition,
            callback,
            parts,
        }
    }

    fn ctx(&self) -> OperationContext<'_> {
        OperationContext::new(&self.parts, self.definition.identity(), self.callback.clone())
    }

    /// This service's store, which is where a window's start instant is held.
    fn store(&self) -> engine::ServiceState<eventsv2::ComAmazonawsEventbridgev2Awseventsv2State> {
        eventsv2::state::service_state(&*self.engine).expect("the store is on this engine")
    }

    /// A bus that has finished provisioning, so it accepts events. Waits for the
    /// CONDITION — the reported `State` — under a generous deadline.
    async fn active_bus(&self, name: &str) -> String {
        let created = CreateEventBus::new(Arc::clone(&self.engine))
            .handle(
                CreateEventBusInput {
                    name: name.to_string(),
                    client_token: Some(fresh_client_token()),
                    ..Default::default()
                },
                &self.ctx(),
            )
            .await
            .unwrap_or_else(|e| panic!("case {name:?}: CreateEventBus must succeed, got {e:?}"));
        let arn = created
            .event_bus_arn
            .unwrap_or_else(|| panic!("case {name:?}: CreateEventBus must report an EventBusArn"));
        let deadline = Instant::now() + POLL_DEADLINE;
        loop {
            let state = DescribeEventBus::new(Arc::clone(&self.engine))
                .handle(
                    DescribeEventBusInput {
                        event_bus_arn: arn.clone(),
                    },
                    &self.ctx(),
                )
                .await
                .unwrap_or_else(|e| panic!("case {name:?}: DescribeEventBus must answer, got {e:?}"))
                .state;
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

    /// Publish one structured entry carrying `deduplication_id`, and report what the
    /// service answered for it.
    async fn publish(
        &self,
        case: &str,
        bus: &str,
        deduplication_id: &str,
        detail: &str,
    ) -> Answered {
        let answer = PutEvents::new(Arc::clone(&self.engine))
            .handle(
                PutEventsInput {
                    event_bus_arn: bus.to_string(),
                    entries: vec![PutEventsRequestEntry {
                        source: SOURCE.to_string(),
                        detail_type: DETAIL_TYPE.to_string(),
                        detail: Some(detail.to_string()),
                        system_metadata: Some(PutEventsSystemMetadata {
                            deduplication_id: Some(deduplication_id.to_string()),
                            ..Default::default()
                        }),
                        ..Default::default()
                    }],
                    ..Default::default()
                },
                &self.ctx(),
            )
            .await
            .unwrap_or_else(|e| panic!("case {case:?}: PutEvents must answer 200, got {e:?}"));
        assert_eq!(
            answer.failed_entry_count, 0,
            "case {case:?}: neither answer is an entry error, got {answer:?}"
        );
        let entry = answer
            .entries
            .unwrap_or_default()
            .into_iter()
            .next()
            .unwrap_or_else(|| panic!("case {case:?}: PutEvents reported no entry"));
        Answered {
            success_code: entry.success_code.unwrap_or_default(),
            event_id: entry.event_id.unwrap_or_default(),
            sequence_number: entry.sequence_number.unwrap_or_default(),
        }
    }

    /// The same, for the raw publish, which indexes the same per-bus store.
    async fn publish_raw(
        &self,
        case: &str,
        bus: &str,
        deduplication_id: &str,
        data: &[u8],
    ) -> Answered {
        let answer = PutRawEvents::new(Arc::clone(&self.engine))
            .handle(
                PutRawEventsInput {
                    event_bus_arn: bus.to_string(),
                    entries: vec![PutRawEventsRequestEntry {
                        data: data.to_vec(),
                        metadata: None,
                        system_metadata: PutRawEventsSystemMetadata {
                            content_type: CONTENT_TYPE.to_string(),
                            deduplication_id: Some(deduplication_id.to_string()),
                            event_group_id: None,
                        },
                    }],
                    ..Default::default()
                },
                &self.ctx(),
            )
            .await
            .unwrap_or_else(|e| panic!("case {case:?}: PutRawEvents must answer 200, got {e:?}"));
        assert_eq!(
            answer.failed_entry_count, 0,
            "case {case:?}: neither answer is an entry error, got {answer:?}"
        );
        let entry = answer
            .entries
            .unwrap_or_default()
            .into_iter()
            .next()
            .unwrap_or_else(|| panic!("case {case:?}: PutRawEvents reported no entry"));
        Answered {
            success_code: entry.success_code.unwrap_or_default(),
            event_id: entry.event_id.unwrap_or_default(),
            sequence_number: entry.sequence_number.unwrap_or_default(),
        }
    }

    /// How many events the bus's log holds, which is what says whether a repeat was
    /// stored.
    fn stored_events(&self, bus: &str) -> usize {
        self.store()
            .lock()
            .event_buses
            .get(bus)
            .map_or(0, |held| held.events.len())
    }

    /// Move the stored window of `deduplication_id` `spent` into the past, which is how a
    /// case observes the far side of a 300-second window without waiting for it.
    ///
    /// Only the instant the window is measured from is touched: nothing about the event,
    /// the log or the bus moves with it.
    fn spend_window(&self, case: &str, bus: &str, deduplication_id: &str, spent: Duration) {
        if spent.is_zero() {
            return;
        }
        let key = eventsv2::state::token_deduplication_key(deduplication_id);
        let store = self.store();
        let mut state = store.lock();
        let held = state
            .event_buses
            .get_mut(bus)
            .unwrap_or_else(|| panic!("case {case:?}: the bus must still be in the store"));
        let first = held
            .deduplicated_events
            .get_mut(&key)
            .unwrap_or_else(|| panic!("case {case:?}: the first publish must have indexed {key:?}"));
        first.first_published_at = first
            .first_published_at
            .checked_sub(spent)
            .unwrap_or(SystemTime::UNIX_EPOCH);
    }
}

/// What one publish answered for its single entry.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Answered {
    success_code: String,
    event_id: String,
    sequence_number: String,
}

/// RULE over the window's own span: a repeat is suppressed while the key is inside its
/// window and published once the window has elapsed.
#[tokio::test]
async fn a_deduplication_id_suppresses_a_repeat_only_inside_its_window() {
    let harness = Harness::new();

    // (case, how much of the window the key has already spent, is the repeat suppressed?)
    let rows: [(&str, Duration, bool); 5] = [
        ("none of the window spent", Duration::ZERO, true),
        ("one second into the window", Duration::from_secs(1), true),
        (
            "all but one second of the window spent",
            DEDUPLICATION_WINDOW - Duration::from_secs(1),
            true,
        ),
        (
            "exactly the whole window spent",
            DEDUPLICATION_WINDOW,
            false,
        ),
        (
            "far past the window",
            DEDUPLICATION_WINDOW * 12,
            false,
        ),
    ];

    for (index, (case, spent, suppressed)) in rows.into_iter().enumerate() {
        // Its own bus per row, because a deduplication store belongs to the bus the
        // entries were published to.
        let bus = harness.active_bus(&format!("dedup-window-bus-{index}")).await;
        let id = format!("business-key-{index}");

        let first = harness
            .publish(case, &bus, &id, r#"{"leg":"first"}"#)
            .await;
        assert_eq!(
            first.success_code, PUBLISHED,
            "case {case:?}: the first publish of a key must be PUBLISHED, got {first:?}"
        );
        let stored_after_first = harness.stored_events(&bus);

        harness.spend_window(case, &bus, &id, spent);

        let repeat = harness
            .publish(case, &bus, &id, r#"{"leg":"repeat"}"#)
            .await;
        let stored_after_repeat = harness.stored_events(&bus);

        if suppressed {
            assert_eq!(
                repeat,
                Answered {
                    success_code: DEDUPLICATED.to_string(),
                    ..first.clone()
                },
                "case {case:?}: a repeat inside the window must be DEDUPLICATED against the \
                 first event, got {repeat:?} beside {first:?}"
            );
            assert_eq!(
                stored_after_repeat, stored_after_first,
                "case {case:?}: a suppressed repeat must store nothing, got {stored_after_repeat} \
                 events after {stored_after_first}"
            );
        } else {
            assert_eq!(
                repeat.success_code, PUBLISHED,
                "case {case:?}: a repeat past the window must be PUBLISHED, got {repeat:?}"
            );
            assert_ne!(
                repeat.event_id, first.event_id,
                "case {case:?}: a republished entry must mint a new EventId, got {repeat:?} \
                 beside {first:?}"
            );
            assert!(
                sequence(&repeat) > sequence(&first),
                "case {case:?}: a republished entry must take a greater SequenceNumber, got \
                 {repeat:?} beside {first:?}"
            );
            assert_eq!(
                stored_after_repeat,
                stored_after_first + 1,
                "case {case:?}: a republished entry must be appended to the log, got \
                 {stored_after_repeat} events after {stored_after_first}"
            );
            // And the republished key starts a window of its OWN: the next repeat is
            // suppressed again.
            let again = harness
                .publish(case, &bus, &id, r#"{"leg":"third"}"#)
                .await;
            assert_eq!(
                again,
                Answered {
                    success_code: DEDUPLICATED.to_string(),
                    ..repeat.clone()
                },
                "case {case:?}: the republished event must start a fresh window, got {again:?} \
                 beside {repeat:?}"
            );
        }
    }
}

/// RULE over the OTHER publish operation: the same window, on the same per-bus store.
#[tokio::test]
async fn the_raw_publish_reads_the_same_window() {
    let harness = Harness::new();
    let bus = harness.active_bus("dedup-window-raw-bus").await;
    let id = "raw-business-key";

    let case = "the raw first publish";
    let first = harness
        .publish_raw(case, &bus, id, br#"{"leg":"first"}"#)
        .await;
    assert_eq!(
        first.success_code, PUBLISHED,
        "case {case:?}: the first publish of a key must be PUBLISHED, got {first:?}"
    );

    let case = "a raw repeat inside the window";
    harness.spend_window(case, &bus, id, DEDUPLICATION_WINDOW - Duration::from_secs(1));
    let inside = harness
        .publish_raw(case, &bus, id, br#"{"leg":"repeat"}"#)
        .await;
    assert_eq!(
        inside,
        Answered {
            success_code: DEDUPLICATED.to_string(),
            ..first.clone()
        },
        "case {case:?}: expected the first event's ids under DEDUPLICATED, got {inside:?}"
    );

    let case = "a raw repeat past the window";
    harness.spend_window(case, &bus, id, Duration::from_secs(1));
    let past = harness
        .publish_raw(case, &bus, id, br#"{"leg":"third"}"#)
        .await;
    assert_eq!(
        past.success_code, PUBLISHED,
        "case {case:?}: a repeat past the window must be PUBLISHED, got {past:?}"
    );
    assert_ne!(
        past.event_id, first.event_id,
        "case {case:?}: a republished entry must mint a new EventId, got {past:?} beside {first:?}"
    );
    assert!(
        sequence(&past) > sequence(&first),
        "case {case:?}: a republished entry must take a greater SequenceNumber, got {past:?} \
         beside {first:?}"
    );
}

/// The `SequenceNumber` a result reports, as the number it names.
fn sequence(result: &Answered) -> u64 {
    result
        .sequence_number
        .parse()
        .unwrap_or_else(|_| panic!("a SequenceNumber must be a number, got {result:?}"))
}
