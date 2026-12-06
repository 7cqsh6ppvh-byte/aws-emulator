// SPDX-License-Identifier: CC0-1.0

//! The ORDER the interaction rows of a dataset group are in when an inference call reads
//! them: oldest first, by the instant each row was recorded.
//!
//! A dataset group holds many event trackers, and the inference plane reads each tracker's
//! whole stream in turn, so the order of the combined rows is a property of the collection
//! and not of the trackers: it has to be established where the rows are collected, for
//! every call and not only for a call whose rows exceed the live bound.
//!
//! Each row of the table below is one way the SAME interactions are spread over the group's
//! trackers — one tracker, two trackers whose key order contradicts the order the rows were
//! recorded in, alternating trackers, three trackers in reverse key order — and every case
//! records the rows through the ingestion operations over the wire, so what the inference
//! plane reads back is what those calls persisted. Every row carries the same client-side
//! instant (`Event$sentAt` / `ActionInteraction$timestamp`), so the only order that can be
//! "oldest first" is the order the rows were recorded in; each row's position in that order
//! travels with it as a property, which reaches the interaction row as a column of its own
//! name.
//!
//! Both interaction streams are driven, because both are collected the same way, and the
//! last test drives the live bound: the rows one call reads are the most recently recorded
//! ones across every tracker, still oldest first.

use std::collections::BTreeMap;
use std::time::{Duration, SystemTime};

use serde_json::json;

use service_com_amazonaws_personalizeevents_amazonpersonalizeevents::state as ingestion;
use service_com_amazonaws_personalizeruntime_amazonpersonalizeruntime::state::{
    self as registry, Campaign, RecipeType,
};

use crate::support::{actions, ids, items, Emulator, ACTION_RECOMMENDATIONS, RECOMMENDATIONS};

/// The dataset group every tracker and campaign of this suite belongs to. A Personalize
/// dataset group's ARN resource is `dataset-group/<name>`.
const GROUP: &str = "arn:aws:personalize:us-east-1:000000000000:dataset-group/row-order";

/// The tracking ids this suite's rows are spread over, in the ASCENDING key order the
/// group's trackers are held in — so a case that records through a later id first makes
/// tracker order and recorded order disagree.
const TRACKING_IDS: [&str; 3] = [
    "tracker-row-order-a",
    "tracker-row-order-b",
    "tracker-row-order-c",
];

/// A `USER_PERSONALIZATION` campaign of the group, read by `GetRecommendations`.
const CAMPAIGN_ITEMS: &str = "arn:aws:personalize:us-east-1:000000000000:campaign/row-order-items";

/// A `PERSONALIZED_ACTIONS` campaign of the group, read by `GetActionRecommendations`.
const CAMPAIGN_ACTIONS: &str =
    "arn:aws:personalize:us-east-1:000000000000:campaign/row-order-actions";

/// `INCLUDE ItemID WHERE Interactions.EVENT_TYPE IN ("purchase")`: the clause that reads
/// the rows this suite records, so each case also asserts they still reach a response.
const FILTER_ITEMS: &str = "arn:aws:personalize:us-east-1:000000000000:filter/row-order-items";

/// The same clause over the Action interactions dataset.
const FILTER_ACTIONS: &str = "arn:aws:personalize:us-east-1:000000000000:filter/row-order-actions";

/// The user every recorded row names, and the user every request personalizes for.
const USER: &str = "user-row-order";

/// The one item every recorded item interaction is about, so one slice holds every row of a
/// case.
const ITEM: &str = "item-0";

/// The one action every recorded action interaction is about.
const ACTION: &str = "action-0";

/// How many entries each fitted catalog holds.
const CATALOG_SIZE: usize = 3;

/// `Event$sentAt` / `ActionInteraction$timestamp`: the client-side instant of an
/// interaction, in the Unix time the member carries. The SAME value for every row of a
/// case, so the order the rows were recorded in is the only order that orders them, and
/// nothing here depends on the wall clock.
const SENT_AT: i64 = 1_764_000_000;

/// The kind every recorded item interaction reports, which the filter clause reads.
const EVENT_TYPE_ITEM: &str = "purchase";

/// The kind every recorded action interaction reports.
const EVENT_TYPE_ACTION: &str = "Taken";

/// An interaction property naming no reserved interaction column, so it reaches the row as
/// a column of its own name: each row's position in the order it was recorded in, which is
/// what the assertions read the order off.
const SEQUENCE_COLUMN: &str = "SEQUENCE";

/// The ingestion routes this suite calls (`PutEvents` `POST /events`,
/// `PutActionInteractions` `POST /action-interactions`).
const EVENTS: &str = "/events";
const ACTION_INTERACTIONS: &str = "/action-interactions";

/// One case: which tracker each row was recorded through, in the order the rows were
/// recorded.
struct Spread {
    case: &'static str,
    /// One entry per row, in recorded order, indexing [`TRACKING_IDS`].
    trackers: &'static [usize],
}

/// The ways the same rows are spread over the group's trackers: the axis the rule
/// generalises over is which tracker holds which row, and how many rows there are.
const SPREADS: [Spread; 5] = [
    Spread {
        case: "every row through one tracker",
        trackers: &[0, 0, 0, 0],
    },
    Spread {
        case: "two trackers, the later-keyed one recorded first",
        trackers: &[1, 1, 0, 0],
    },
    Spread {
        case: "two trackers, alternating",
        trackers: &[0, 1, 0, 1],
    },
    Spread {
        case: "three trackers in reverse key order",
        trackers: &[2, 2, 1, 1, 0, 0],
    },
    Spread {
        case: "three trackers, one row each, reverse key order",
        trackers: &[2, 1, 0],
    },
];

/// An emulator with both data planes mounted, the group's trackers registered and the two
/// campaigns and two filters this suite reads.
///
/// The trackers are minted by the Amazon Personalize CONTROL plane and the campaigns and
/// filters by its `CreateCampaign` / `CreateFilter`, so this fixture seeds them through the
/// seams those operations use.
fn seeded() -> Emulator {
    let emulator = Emulator::with_ingestion();
    let engine = &*emulator.engine;

    register_trackers(engine, &TRACKING_IDS.map(String::from));

    let fitted_at = SystemTime::now();
    assert!(
        registry::register_campaign(
            engine,
            Campaign::new(
                CAMPAIGN_ITEMS,
                "row-order-items",
                RecipeType::UserPersonalization,
                items(CATALOG_SIZE)
            )
            .fitted_to(GROUP, fitted_at)
        ),
        "the campaign seam must register the Items campaign"
    );
    assert!(
        registry::register_campaign(
            engine,
            Campaign::new_actions(CAMPAIGN_ACTIONS, "row-order-actions", actions(CATALOG_SIZE))
                .fitted_to(GROUP, fitted_at)
        ),
        "the campaign seam must register the Actions campaign"
    );

    for (arn, expression) in [
        (
            FILTER_ITEMS,
            "INCLUDE ItemID WHERE Interactions.EVENT_TYPE IN (\"purchase\")",
        ),
        (
            FILTER_ACTIONS,
            "INCLUDE ActionID WHERE Action_Interactions.EVENT_TYPE IN (\"Taken\")",
        ),
    ] {
        assert_eq!(
            registry::register_filter(engine, arn, expression),
            Ok(true),
            "case {arn}: the filter seam must accept {expression:?}"
        );
    }
    emulator
}

/// Register `tracking_ids` as trackers of [`GROUP`], the way the control plane's
/// `CreateEventTracker` mints them.
fn register_trackers(engine: &::engine::InMemoryEngine, tracking_ids: &[String]) {
    let store =
        engine.state::<ingestion::ComAmazonawsPersonalizeeventsAmazonpersonalizeeventsState>();
    let mut store = store.lock();
    for tracking_id in tracking_ids {
        store
            .register_event_tracker(tracking_id, Some(GROUP.to_string()))
            .unwrap_or_else(|| {
                panic!("the ingestion store accepts the event tracker {tracking_id}")
            });
    }
}

/// The `properties` one row carries: its position in the order the rows were recorded,
/// under a name no interaction column is reserved for.
fn sequence_properties(sequence: usize) -> String {
    json!({ SEQUENCE_COLUMN: sequence.to_string() }).to_string()
}

/// Record one item interaction for [`ITEM`] through `PutEvents` on `tracking_id`, carrying
/// its position in the recorded order.
async fn record_event(emulator: &Emulator, tracking_id: &str, sequence: usize) {
    emulator
        .ingest(
            EVENTS,
            json!({
                "trackingId": tracking_id,
                "sessionId": format!("session-{USER}"),
                "userId": USER,
                "eventList": [{
                    "eventId": format!("row-order-event-{sequence}"),
                    "eventType": EVENT_TYPE_ITEM,
                    "sentAt": SENT_AT,
                    "itemId": ITEM,
                    "properties": sequence_properties(sequence),
                }],
            }),
        )
        .await;
}

/// The same for one action interaction, through `PutActionInteractions`.
async fn record_action_interaction(emulator: &Emulator, tracking_id: &str, sequence: usize) {
    emulator
        .ingest(
            ACTION_INTERACTIONS,
            json!({
                "trackingId": tracking_id,
                "actionInteractions": [{
                    "eventId": format!("row-order-action-{sequence}"),
                    "actionId": ACTION,
                    "sessionId": format!("session-{USER}"),
                    "userId": USER,
                    "eventType": EVENT_TYPE_ACTION,
                    "timestamp": SENT_AT,
                    "properties": sequence_properties(sequence),
                }],
            }),
        )
        .await;
}

/// The [`SEQUENCE_COLUMN`] of one interaction row, as a number.
fn sequence_of(row: &BTreeMap<String, String>) -> usize {
    let value = row.get(SEQUENCE_COLUMN).unwrap_or_else(|| {
        panic!("case row columns: the row {row:?} carries no {SEQUENCE_COLUMN} column")
    });
    value.parse().unwrap_or_else(|error| {
        panic!("case row columns: the {SEQUENCE_COLUMN} of {row:?} is a number, got {error}")
    })
}

/// The recorded positions of the item-interaction rows the inference plane reads for
/// [`USER`] and [`ITEM`], in the order the slice holds them.
fn item_row_order(emulator: &Emulator) -> Vec<usize> {
    registry::ingested::live_view(&*emulator.engine, Some(GROUP), None)
        .interactions_of(USER)
        .of(ITEM)
        .iter()
        .map(sequence_of)
        .collect()
}

/// The same for the action-interaction rows of [`ACTION`].
fn action_row_order(emulator: &Emulator) -> Vec<usize> {
    registry::ingested::live_view(&*emulator.engine, Some(GROUP), None)
        .action_interactions_of(USER)
        .of(ACTION)
        .iter()
        .map(sequence_of)
        .collect()
}

/// The first position at which `order` stops ascending, with the offending pair.
fn first_descent(order: &[usize]) -> Option<(usize, usize, usize)> {
    order
        .windows(2)
        .position(|pair| pair[0] >= pair[1])
        .map(|index| (index, order[index], order[index + 1]))
}

#[tokio::test]
async fn the_rows_of_a_group_s_trackers_are_read_oldest_first() {
    for spread in &SPREADS {
        let emulator = seeded();
        for (sequence, tracker) in spread.trackers.iter().enumerate() {
            record_event(&emulator, TRACKING_IDS[*tracker], sequence).await;
            record_action_interaction(&emulator, TRACKING_IDS[*tracker], sequence).await;
        }

        // The rows were recorded in position order, so the order every reader is promised
        // is exactly that sequence, whichever tracker each row went through.
        let expected: Vec<usize> = (0..spread.trackers.len()).collect();
        for (stream, actual) in [
            ("item interactions", item_row_order(&emulator)),
            ("action interactions", action_row_order(&emulator)),
        ] {
            assert_eq!(
                actual, expected,
                "case {:?} on {stream}: expected the rows oldest first as {expected:?}, got \
                 {actual:?}",
                spread.case
            );
        }
    }
}

#[tokio::test]
async fn ordering_the_rows_leaves_what_an_interaction_clause_selects_unchanged() {
    for spread in &SPREADS {
        let emulator = seeded();
        for (sequence, tracker) in spread.trackers.iter().enumerate() {
            record_event(&emulator, TRACKING_IDS[*tracker], sequence).await;
            record_action_interaction(&emulator, TRACKING_IDS[*tracker], sequence).await;
        }

        // Every row of the case is an interaction of this user with the one entry, so a
        // clause including what they interacted with selects exactly that entry — however
        // the rows were spread over the trackers.
        for (stream, route, campaign, filter, list, id_member, entry) in [
            (
                "item interactions",
                RECOMMENDATIONS,
                CAMPAIGN_ITEMS,
                FILTER_ITEMS,
                "itemList",
                "itemId",
                ITEM,
            ),
            (
                "action interactions",
                ACTION_RECOMMENDATIONS,
                CAMPAIGN_ACTIONS,
                FILTER_ACTIONS,
                "actionList",
                "actionId",
                ACTION,
            ),
        ] {
            let response = emulator
                .ok(
                    route,
                    json!({
                        "campaignArn": campaign,
                        "userId": USER,
                        "numResults": CATALOG_SIZE,
                        "filterArn": filter,
                    }),
                )
                .await;
            let selected = ids(&response, list, id_member);
            assert_eq!(
                selected,
                vec![entry.to_string()],
                "case {:?} on {stream}: expected only {entry}, got {selected:?}",
                spread.case
            );
        }
    }
}

#[test]
fn the_live_bound_keeps_the_most_recently_recorded_rows_across_every_tracker() {
    // One tracker retains only its own most recent rows, so reaching the inference plane's
    // bound takes several trackers: enough of them to hold one tracker's worth of rows MORE
    // than the bound keeps, which is what makes the dropped rows observable.
    let total = registry::ingested::MAX_LIVE_INTERACTIONS + ingestion::MAX_EVENTS_PER_TRACKER;
    let trackers = total / ingestion::MAX_EVENTS_PER_TRACKER;
    let tracking_ids: Vec<String> = (0..trackers)
        .map(|index| format!("tracker-row-order-bound-{index:02}"))
        .collect();

    let emulator = Emulator::new();
    register_trackers(&emulator.engine, &tracking_ids);

    // Recorded round-robin over the trackers, so the recorded order and the trackers' key
    // order disagree for all but the first row of each tracker. The instants are set here
    // rather than taken from the clock, so the case is the same on every host; the rows go
    // into the store the way the ingestion plane appends them.
    let base = SystemTime::UNIX_EPOCH + Duration::from_secs(SENT_AT as u64);
    {
        let store = emulator
            .engine
            .state::<ingestion::ComAmazonawsPersonalizeeventsAmazonpersonalizeeventsState>();
        let mut store = store.lock();
        for sequence in 0..total {
            let tracking_id = &tracking_ids[sequence % trackers];
            let received_at = base + Duration::from_micros(sequence as u64);
            let properties = Some(json!({ SEQUENCE_COLUMN: sequence.to_string() }));
            let tracker = store
                .event_tracker_mut(tracking_id)
                .unwrap_or_else(|| panic!("the tracker {tracking_id} is registered"));
            tracker.push_event(ingestion::StoredEvent {
                event_id: format!("row-order-bound-event-{sequence}"),
                event_type: EVENT_TYPE_ITEM.to_string(),
                sent_at: ::aws_smithy_types::DateTime::from_secs(SENT_AT),
                received_at,
                session_id: format!("session-{USER}"),
                user_id: Some(USER.to_string()),
                item_id: Some(ITEM.to_string()),
                event_value: None,
                properties: properties.clone(),
                recommendation_id: None,
                impression: Vec::new(),
                metric_attribution: None,
            });
            tracker.push_action_interaction(ingestion::StoredActionInteraction {
                event_id: format!("row-order-bound-action-{sequence}"),
                action_id: ACTION.to_string(),
                session_id: format!("session-{USER}"),
                user_id: Some(USER.to_string()),
                event_type: EVENT_TYPE_ACTION.to_string(),
                timestamp: ::aws_smithy_types::DateTime::from_secs(SENT_AT),
                received_at,
                recommendation_id: None,
                impression: Vec::new(),
                properties,
            });
        }
    }

    let bound = registry::ingested::MAX_LIVE_INTERACTIONS;
    for (stream, order) in [
        ("item interactions", item_row_order(&emulator)),
        ("action interactions", action_row_order(&emulator)),
    ] {
        assert_eq!(
            order.len(),
            bound,
            "case the live bound on {stream}: expected {bound} rows out of {total} recorded, \
             got {}",
            order.len()
        );
        assert_eq!(
            order.first().copied(),
            Some(total - bound),
            "case the live bound on {stream}: expected the oldest KEPT row to be the one \
             recorded at {}, got {:?}",
            total - bound,
            order.first()
        );
        assert_eq!(
            order.last().copied(),
            Some(total - 1),
            "case the live bound on {stream}: expected the newest row to be the one recorded \
             last ({}), got {:?}",
            total - 1,
            order.last()
        );
        let descent = first_descent(&order);
        assert!(
            descent.is_none(),
            "case the live bound on {stream}: expected the kept rows oldest first, got \
             {descent:?} (position, row, next row)"
        );
    }
}
