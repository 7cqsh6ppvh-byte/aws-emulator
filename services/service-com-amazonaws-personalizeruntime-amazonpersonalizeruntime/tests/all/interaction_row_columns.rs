// SPDX-License-Identifier: CC0-1.0

//! The ONE rendering of an ingested interaction record into the column row a filter
//! clause reads, driven through BOTH interaction streams.
//!
//! Which reserved columns a row derives — the user, the entity it is about, its instant in
//! Unix seconds, its kind, the ids it impressed as the `|`-separated text a Personalize
//! categorical column holds, and the recommendation it answered — and that the record's own
//! `properties` are merged in afterwards, so a property can never shadow a derived column,
//! is one rule for both streams: an item-interaction clause (`Interactions.<COLUMN>`, read
//! by `GetRecommendations`) and an action-interaction clause (`Action_Interactions.<COLUMN>`,
//! read by `GetActionRecommendations`) therefore read the same row for equivalent records.
//!
//! One row of the table below is one reserved column and one predicate over it, written
//! once and applied to both streams: the suite asserts each stream's own verdict AND that
//! the two agree, which is what a single rendering guarantees.
//!
//! The rendering's three parameters are not shared and are not asserted to agree: which
//! reserved column names the entity a row is about, which member carries the instant, and
//! `EVENT_VALUE`, which only an item-interaction record carries (`event_propagation.rs`
//! owns that asymmetry).
//!
//! Both services are mounted on ONE engine and every call goes over the wire: the
//! interaction and the action interaction are PUT through the ingestion operations, and what
//! they recorded is read back through an inference response.

use std::time::SystemTime;

use serde_json::{json, Value};

use service_com_amazonaws_personalizeevents_amazonpersonalizeevents::state as ingestion;
use service_com_amazonaws_personalizeruntime_amazonpersonalizeruntime::state::{
    self as registry, Campaign, RecipeType,
};

use crate::support::{actions, ids, items, Emulator, ACTION_RECOMMENDATIONS, RECOMMENDATIONS};

/// The dataset group both campaigns of this suite are fitted to, and the group the one
/// event tracker belongs to. A Personalize dataset group's ARN resource is
/// `dataset-group/<name>`.
const GROUP: &str = "arn:aws:personalize:us-east-1:000000000000:dataset-group/shared-row";

/// The tracking id both streams are recorded through.
const TRACKING_ID: &str = "tracker-shared-row";

/// A `USER_PERSONALIZATION` campaign of the group, read by `GetRecommendations`.
const CAMPAIGN_ITEMS: &str =
    "arn:aws:personalize:us-east-1:000000000000:campaign/shared-row-items";

/// A `PERSONALIZED_ACTIONS` campaign of the group, read by `GetActionRecommendations`.
const CAMPAIGN_ACTIONS: &str =
    "arn:aws:personalize:us-east-1:000000000000:campaign/shared-row-actions";

/// How many entries each fitted catalog holds: enough that an `INCLUDE` expression
/// selecting the one entry an interaction is about is a strict subset of it.
const CATALOG_SIZE: usize = 3;

/// The user both records name, and the user every request personalizes for.
const USER: &str = "user-shared-row";

/// A user no record names, for the row that reads the `USER_ID` column against another
/// user.
const OTHER_USER: &str = "user-nothing-recorded";

/// `Event$sentAt` / `ActionInteraction$timestamp`: the client-side instant of the
/// interaction, in the Unix time the member carries. Fixed, so nothing here depends on the
/// wall clock.
const INSTANT_SECONDS: i64 = 1_764_000_000;

/// The kind both records report. `EVENT_TYPE` is a reserved interaction column.
const EVENT_TYPE: &str = "Taken";

/// The ids both records impressed, which a row holds under `IMPRESSION` as one
/// `|`-separated value.
const IMPRESSION: [&str; 3] = ["shown-first", "shown-second", "shown-third"];

/// An id neither record impressed.
const NOT_IMPRESSED: &str = "shown-never";

/// The recommendation both records answered (`Event$recommendationId` /
/// `ActionInteraction$recommendationId`).
const RECOMMENDATION_ID: &str = "rid-shared-row";

/// A `properties` member naming no reserved column at all, which reaches a column of its
/// own name on either stream.
const SURFACE: &str = "email";

/// The ingestion routes this suite calls (`PutEvents` `POST /events`,
/// `PutActionInteractions` `POST /action-interactions`).
const EVENTS: &str = "/events";
const ACTION_INTERACTIONS: &str = "/action-interactions";

/// One interaction stream, as this suite drives it: the operation that reads it, the
/// dataset name a clause over it writes, the reserved column naming the entity its rows are
/// about, and the entry the one recorded row is about.
struct Stream {
    name: &'static str,
    /// The slug the filters of this stream are addressed by.
    slug: &'static str,
    /// The inference route reading this stream.
    route: &'static str,
    /// The campaign that route is called with.
    campaign: &'static str,
    /// The response list member and the id member of its entries.
    list: &'static str,
    id_member: &'static str,
    /// The subject an expression selecting this stream's entity writes.
    subject: &'static str,
    /// The interaction dataset a clause over this stream names.
    dataset: &'static str,
    /// The reserved column naming the entity a row of this stream is about.
    entity_column: &'static str,
    /// The entry the recorded row is about.
    entity_id: &'static str,
    /// The entry the record's own `properties` name under the entity id column — a column
    /// the row DERIVES, so this value must reach no column.
    shadow_entity_id: &'static str,
}

/// The item-interaction stream.
const ITEM_STREAM: Stream = Stream {
    name: "item interactions",
    slug: "items",
    route: RECOMMENDATIONS,
    campaign: CAMPAIGN_ITEMS,
    list: "itemList",
    id_member: "itemId",
    subject: "ItemID",
    dataset: "Interactions",
    entity_column: "ITEM_ID",
    entity_id: "item-0",
    shadow_entity_id: "item-2",
};

/// The action-interaction stream.
const ACTION_STREAM: Stream = Stream {
    name: "action interactions",
    slug: "actions",
    route: ACTION_RECOMMENDATIONS,
    campaign: CAMPAIGN_ACTIONS,
    list: "actionList",
    id_member: "actionId",
    subject: "ActionID",
    dataset: "Action_Interactions",
    entity_column: "ACTION_ID",
    entity_id: "action-0",
    shadow_entity_id: "action-2",
};

/// One case of the shared rule: the reserved column a clause reads, the predicate it
/// applies to it, and whether the recorded row satisfies it.
///
/// `{ENTITY_COLUMN}` in `column` and `{ENTITY_ID}` / `{SHADOW_ENTITY_ID}` in `predicate`
/// stand for the stream's own entity — the `ITEM_ID` column and the item an item
/// interaction is about, the `ACTION_ID` column and the action of an action one — which is
/// the one input the two streams genuinely differ in here.
struct Row {
    case: &'static str,
    column: &'static str,
    predicate: &'static str,
    /// Whether the entry the recorded interaction is about survives an `INCLUDE`
    /// expression carrying this clause.
    kept: bool,
}

/// The filter ARN a row's expression over `stream` is registered under.
fn filter_arn(stream: &Stream, index: usize) -> String {
    format!(
        "arn:aws:personalize:us-east-1:000000000000:filter/shared-row-{}-{index}",
        stream.slug
    )
}

/// The expression `row` becomes over `stream`: an `INCLUDE` of that stream's entity whose
/// one clause reads the row's column of that stream's interaction dataset.
fn expression(stream: &Stream, row: &Row) -> String {
    let column = row.column.replace("{ENTITY_COLUMN}", stream.entity_column);
    let predicate = row
        .predicate
        .replace("{SHADOW_ENTITY_ID}", stream.shadow_entity_id)
        .replace("{ENTITY_ID}", stream.entity_id);
    format!(
        "INCLUDE {} WHERE {}.{column} {predicate}",
        stream.subject, stream.dataset
    )
}

/// An emulator with both data planes mounted, the group's event tracker registered, the two
/// campaigns of the group fitted to it, and one filter per row and stream.
fn seeded(rows: &[Row]) -> Emulator {
    let emulator = Emulator::with_ingestion();
    let engine = &*emulator.engine;

    {
        let store =
            engine.state::<ingestion::ComAmazonawsPersonalizeeventsAmazonpersonalizeeventsState>();
        let mut store = store.lock();
        store
            .register_event_tracker(TRACKING_ID, Some(GROUP.to_string()))
            .expect("the ingestion store accepts the event tracker");
    }

    // Both campaigns were fitted BEFORE this suite records anything, the way
    // `CreateCampaign` records the instant of the solution version it deploys.
    let fitted_at = SystemTime::now();
    assert!(
        registry::register_campaign(
            engine,
            Campaign::new(
                CAMPAIGN_ITEMS,
                "shared-row-items",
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
            Campaign::new_actions(
                CAMPAIGN_ACTIONS,
                "shared-row-actions",
                actions(CATALOG_SIZE)
            )
            .fitted_to(GROUP, fitted_at)
        ),
        "the campaign seam must register the Actions campaign"
    );

    for (index, row) in rows.iter().enumerate() {
        for stream in [&ITEM_STREAM, &ACTION_STREAM] {
            let expression = expression(stream, row);
            assert_eq!(
                registry::register_filter(engine, filter_arn(stream, index), &expression),
                Ok(true),
                "case {:?} on {}: the filter seam must accept {expression:?}",
                row.case,
                stream.name
            );
        }
    }
    emulator
}

/// The `properties` one record of `stream` carries: one member naming the entity id column
/// the row DERIVES (whose value must reach no column) and one naming no reserved column at
/// all (which reaches a column of its own name).
///
/// The two streams name that first member differently for the same reason their rows derive
/// a different entity id column.
fn properties(stream: &Stream) -> Value {
    json!({ stream.entity_column: stream.shadow_entity_id, "SURFACE": SURFACE })
}

/// Record the two equivalent interactions — the same user, the same instant, the same kind,
/// the same impression, the same recommendation id and the same properties — one per
/// stream, through the ingestion operations that own them.
async fn record_both_streams(emulator: &Emulator) {
    emulator
        .ingest(
            EVENTS,
            json!({
                "trackingId": TRACKING_ID,
                "sessionId": format!("session-{USER}"),
                "userId": USER,
                "eventList": [{
                    "eventId": "shared-row-event",
                    "eventType": EVENT_TYPE,
                    "sentAt": INSTANT_SECONDS,
                    "itemId": ITEM_STREAM.entity_id,
                    "impression": IMPRESSION,
                    "recommendationId": RECOMMENDATION_ID,
                    "properties": properties(&ITEM_STREAM).to_string(),
                }],
            }),
        )
        .await;
    emulator
        .ingest(
            ACTION_INTERACTIONS,
            json!({
                "trackingId": TRACKING_ID,
                "actionInteractions": [{
                    "eventId": "shared-row-action-interaction",
                    "actionId": ACTION_STREAM.entity_id,
                    "sessionId": format!("session-{USER}"),
                    "userId": USER,
                    "eventType": EVENT_TYPE,
                    "timestamp": INSTANT_SECONDS,
                    "impression": IMPRESSION,
                    "recommendationId": RECOMMENDATION_ID,
                    "properties": properties(&ACTION_STREAM).to_string(),
                }],
            }),
        )
        .await;
}

/// The ids `stream`'s operation reports under the filter `filter_arn`, personalizing for
/// `user`, sorted.
async fn selected(
    emulator: &Emulator,
    stream: &Stream,
    user: &str,
    filter_arn: &str,
) -> Vec<String> {
    let response = emulator
        .ok(
            stream.route,
            json!({
                "campaignArn": stream.campaign,
                "userId": user,
                "numResults": CATALOG_SIZE,
                "filterArn": filter_arn,
            }),
        )
        .await;
    let mut returned = ids(&response, stream.list, stream.id_member);
    returned.sort();
    returned
}

#[tokio::test]
async fn both_interaction_streams_render_one_recorded_row_the_same_way() {
    // Each row is one reserved column of the shared rendering and one predicate over it,
    // applied to BOTH streams. The rows differ along what the rule generalises over: which
    // column the clause reads, whether the row derived a value for it, the form that value
    // is rendered in (a joined list, Unix seconds), the predicate (set membership, equality,
    // ordering) and whether the row satisfies it.
    let rows: [Row; 15] = [
        Row {
            case: "USER_ID, the user the call that recorded the row named",
            column: "USER_ID",
            predicate: "IN (\"user-shared-row\")",
            kept: true,
        },
        Row {
            case: "USER_ID, read against another user",
            column: "USER_ID",
            predicate: "IN (\"user-nothing-recorded\")",
            kept: false,
        },
        Row {
            case: "the entity id column the row derives, read against its own entity",
            column: "{ENTITY_COLUMN}",
            predicate: "IN (\"{ENTITY_ID}\")",
            kept: true,
        },
        Row {
            case: "the entity id column, read against an entity the row is not about",
            column: "{ENTITY_COLUMN}",
            predicate: "= \"entity-the-row-is-not-about\"",
            kept: false,
        },
        Row {
            case: "TIMESTAMP, the instant of the interaction in Unix seconds",
            column: "TIMESTAMP",
            predicate: "= 1764000000",
            kept: true,
        },
        Row {
            case: "TIMESTAMP, read against the same instant in milliseconds",
            column: "TIMESTAMP",
            predicate: "= 1764000000000",
            kept: false,
        },
        Row {
            case: "TIMESTAMP, ordered against the second before the interaction",
            column: "TIMESTAMP",
            predicate: "> 1763999999",
            kept: true,
        },
        Row {
            case: "TIMESTAMP, ordered against the second after the interaction",
            column: "TIMESTAMP",
            predicate: ">= 1764000001",
            kept: false,
        },
        Row {
            case: "EVENT_TYPE, the kind the record reports",
            column: "EVENT_TYPE",
            predicate: "IN (\"Taken\")",
            kept: true,
        },
        Row {
            case: "the entity id column, which a property of the same name cannot shadow",
            column: "{ENTITY_COLUMN}",
            predicate: "IN (\"{SHADOW_ENTITY_ID}\")",
            kept: false,
        },
        Row {
            case: "IMPRESSION, one of the ids the row impressed",
            column: "IMPRESSION",
            predicate: "IN (\"shown-second\")",
            kept: true,
        },
        Row {
            case: "IMPRESSION, an id the row did not impress",
            column: "IMPRESSION",
            predicate: "IN (\"shown-never\")",
            kept: false,
        },
        Row {
            case: "RECOMMENDATION_ID, the recommendation the record answered",
            column: "RECOMMENDATION_ID",
            predicate: "IN (\"rid-shared-row\")",
            kept: true,
        },
        Row {
            case: "a property naming no reserved column, which the merge keeps",
            column: "SURFACE",
            predicate: "IN (\"email\")",
            kept: true,
        },
        Row {
            case: "a property naming no reserved column, read against another value",
            column: "SURFACE",
            predicate: "IN (\"letter\")",
            kept: false,
        },
    ];
    // The values the rows write are the ones the fixture records, so a row that drifts from
    // the fixture cannot pass by accident.
    assert!(
        IMPRESSION.contains(&"shown-second") && !IMPRESSION.contains(&NOT_IMPRESSED),
        "case fixture: the impressed ids are {IMPRESSION:?} and {NOT_IMPRESSED} is not one"
    );
    assert_eq!(
        SURFACE, "email",
        "case fixture: the property the rows read is the one the records carry, got {SURFACE}"
    );

    let emulator = seeded(&rows);
    record_both_streams(&emulator).await;

    for (index, row) in rows.iter().enumerate() {
        let mut verdicts = Vec::new();
        for stream in [&ITEM_STREAM, &ACTION_STREAM] {
            let expected: Vec<String> = if row.kept {
                vec![stream.entity_id.to_string()]
            } else {
                Vec::new()
            };
            let returned = selected(&emulator, stream, USER, &filter_arn(stream, index)).await;
            assert_eq!(
                returned, expected,
                "case {:?} on {}: expected {expected:?}, got {returned:?}",
                row.case, stream.name
            );
            verdicts.push(!returned.is_empty());
        }
        assert_eq!(
            verdicts[0], verdicts[1],
            "case {:?}: both streams render one recorded row the same way, got {} for {} \
             and {} for {}",
            row.case, verdicts[0], ITEM_STREAM.name, verdicts[1], ACTION_STREAM.name
        );
    }

    // The rule also decides WHOSE interactions a clause reads: a user who recorded nothing
    // satisfies no interaction clause on either stream, so the same filters select nothing
    // for them.
    for stream in [&ITEM_STREAM, &ACTION_STREAM] {
        let returned = selected(&emulator, stream, OTHER_USER, &filter_arn(stream, 0)).await;
        assert!(
            returned.is_empty(),
            "case {:?} on {}: a user who recorded nothing satisfies no interaction clause, \
             got {returned:?}",
            "USER_ID, for a user who recorded nothing",
            stream.name
        );
    }
}
