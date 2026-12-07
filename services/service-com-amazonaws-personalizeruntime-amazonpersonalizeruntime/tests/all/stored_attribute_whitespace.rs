// SPDX-License-Identifier: CC0-1.0

//! What a filter clause compares on the STORED side: the text the row holds for the
//! clause's column, split only on the `|` that separates the several values one column
//! holds.
//!
//! A stored value is dataset content, so nothing is taken off its ends: a value a
//! request names selects exactly the rows whose stored text it IS. The two sides of a
//! comparison are therefore shaped by their own rules only — the delimiters a caller
//! wrote are removed where the request's `filterValues` text is read (a quoted value
//! stands for the text BETWEEN the quotes, a bare one for itself without the whitespace
//! that surrounds a separator), and nothing is removed from the dataset's side. A
//! comparison of QUANTITIES is unaffected, because the number a value names is read past
//! the whitespace around it.
//!
//! The rule lives in the one evaluator all three runtime operations share
//! (`GetActionRecommendations`, `GetRecommendations`, `GetPersonalizedRanking`) and is
//! applied to both row sources a clause can read — a catalog entry's own metadata and a
//! recorded interaction's columns — so the suites below drive it over every operation and
//! both sources, as TABLES whose rows differ in WHERE the stored value carries
//! whitespace (leading, trailing, both, inside, around one of several values), which
//! whitespace character pads it, the form the request writes the value in (quoted, the
//! same quoted form with its JSON escaping left in, bare), the predicate applied (`IN`,
//! `NOT IN`, `=`, `>=`) and the filter kind (`INCLUDE`, `EXCLUDE`). Every expected set is
//! computed from the seeded catalog by the rule, so no row can pass against a canned
//! list.

use std::time::SystemTime;

use serde_json::{json, Value};

use service_com_amazonaws_personalizeevents_amazonpersonalizeevents::state as ingestion;
use service_com_amazonaws_personalizeruntime_amazonpersonalizeruntime::state::{
    self as registry, Action, Campaign, Item, RecipeType,
};

use crate::support::{
    ids, Emulator, ACTION_RECOMMENDATIONS, COLUMN_GENRE, PERSONALIZE_RANKING, RECOMMENDATIONS,
};

/// The `PERSONALIZED_ACTIONS` campaign the Actions rows recommend from.
const CAMPAIGN_ACTIONS: &str =
    "arn:aws:personalize:us-east-1:000000000000:campaign/padded-actions";
/// The `USER_PERSONALIZATION` campaign the Items rows read.
const CAMPAIGN_USER: &str = "arn:aws:personalize:us-east-1:000000000000:campaign/padded-user";
/// The `PERSONALIZED_RANKING` campaign the Items rows re-rank against.
const CAMPAIGN_RANKING: &str =
    "arn:aws:personalize:us-east-1:000000000000:campaign/padded-ranking";

/// `INCLUDE ActionID WHERE Actions.CHANNEL IN ($CHANNEL)`.
const FILTER_INCLUDE_CHANNEL: &str =
    "arn:aws:personalize:us-east-1:000000000000:filter/padded-include-channel";
/// `EXCLUDE ActionID WHERE Actions.CHANNEL IN ($CHANNEL)`.
const FILTER_EXCLUDE_CHANNEL: &str =
    "arn:aws:personalize:us-east-1:000000000000:filter/padded-exclude-channel";
/// `INCLUDE ActionID WHERE Actions.CHANNEL NOT IN ($CHANNEL)`.
const FILTER_OTHER_CHANNELS: &str =
    "arn:aws:personalize:us-east-1:000000000000:filter/padded-other-channels";
/// `INCLUDE ActionID WHERE Actions.CHANNEL = $CHANNEL`.
const FILTER_CHANNEL_EQUALS: &str =
    "arn:aws:personalize:us-east-1:000000000000:filter/padded-channel-equals";
/// `INCLUDE ActionID WHERE Actions.VALUE >= $VALUE`.
const FILTER_FROM_VALUE: &str =
    "arn:aws:personalize:us-east-1:000000000000:filter/padded-from-value";
/// `INCLUDE ActionID WHERE Actions.VALUE = $VALUE`.
const FILTER_VALUE_EQUALS: &str =
    "arn:aws:personalize:us-east-1:000000000000:filter/padded-value-equals";
/// `INCLUDE ItemID WHERE Items.GENRE IN ($GENRE)`.
const FILTER_INCLUDE_GENRE: &str =
    "arn:aws:personalize:us-east-1:000000000000:filter/padded-include-genre";

/// The categorical Actions column the string rows filter on.
const COLUMN_CHANNEL: &str = "CHANNEL";
/// The numeric Actions column the comparison rows filter on.
const COLUMN_VALUE: &str = "VALUE";

/// The `CHANNEL` values the seeded Actions catalog cycles through: the same text padded
/// in each of the ways a dataset column can carry it, plus one entry holding it as one of
/// SEVERAL values (`|` is the separator a Personalize Actions CSV writes within one
/// column) and one entry holding text the rows never name.
///
/// Test data: the forms differ along what the rule generalises over — which end carries
/// the whitespace, which whitespace character it is, and whether the padded text is the
/// column's only value.
const CHANNELS: [&str; 7] = [
    "Email",
    " Email",
    "Email ",
    " Email ",
    "\tEmail",
    "App| Email",
    "Push",
];

/// How many entries the seeded Actions catalog holds — a multiple of [`CHANNELS`], so
/// every form is carried by more than one action.
const ACTION_CATALOG_SIZE: usize = 14;

/// How far apart two neighbouring actions' `VALUE` columns sit.
const VALUE_STEP: i64 = 2;

/// The Actions catalog the rows filter.
///
/// `base_score` falls with the index, so the stored popularity order is known to the
/// test. `VALUE` rises with it and every SECOND entry stores it padded, so a comparison
/// row covers both a padded and an unpadded spelling of a quantity.
fn action_catalog() -> Vec<Action> {
    (0..ACTION_CATALOG_SIZE)
        .map(|index| {
            let value = index as i64 * VALUE_STEP;
            let stored_value = if index % 2 == 0 {
                format!("  {value}\t")
            } else {
                value.to_string()
            };
            Action::new(format!("action-{index}"), (ACTION_CATALOG_SIZE - index) as f64)
                .with_attribute(COLUMN_CHANNEL, CHANNELS[index % CHANNELS.len()])
                .with_attribute(COLUMN_VALUE, stored_value)
        })
        .collect()
}

/// The `GENRE` values the seeded Items catalog cycles through: the same padding forms,
/// over the Items dataset.
const GENRES: [&str; 4] = ["Comedy", " Comedy", "Comedy ", "Drama| Comedy"];

/// How many entries the seeded Items catalog holds — a multiple of [`GENRES`].
const CATALOG_SIZE: usize = 12;

/// The Items catalog the Items rows filter.
fn catalog() -> Vec<Item> {
    (0..CATALOG_SIZE)
        .map(|index| {
            Item::new(format!("item-{index}"), (CATALOG_SIZE - index) as f64)
                .with_attribute(COLUMN_GENRE, GENRES[index % GENRES.len()])
        })
        .collect()
}

/// Whether a stored column's text holds `wanted` as one of the values it carries: the
/// column is split on `|` and each value compared AS STORED, whitespace included.
fn holds(stored: Option<&str>, wanted: &str) -> bool {
    stored.is_some_and(|stored| stored.split('|').any(|held| held == wanted))
}

/// Whether a stored action's `CHANNEL` column holds `wanted`.
fn on_channel(action: &Action, wanted: &str) -> bool {
    holds(
        action.attributes.get(COLUMN_CHANNEL).map(String::as_str),
        wanted,
    )
}

/// Whether a stored item's `GENRE` column holds `wanted`.
fn in_genre(item: &Item, wanted: &str) -> bool {
    holds(item.attributes.get(COLUMN_GENRE).map(String::as_str), wanted)
}

/// The quantity a stored `VALUE` column names: the number its text spells, read past the
/// whitespace around it.
fn value(action: &Action) -> i64 {
    action
        .attributes
        .get(COLUMN_VALUE)
        .and_then(|held| held.trim().parse().ok())
        .unwrap_or_default()
}

/// An emulator holding the two catalogs' campaigns and every filter the rows bind.
fn seeded() -> Emulator {
    let emulator = Emulator::new();
    let engine = &*emulator.engine;

    assert!(
        registry::register_campaign(
            engine,
            Campaign::new_actions(CAMPAIGN_ACTIONS, "padded-actions", action_catalog()),
        ),
        "the campaign seam must register the actions campaign"
    );
    for (arn, recipe_type) in [
        (CAMPAIGN_USER, RecipeType::UserPersonalization),
        (CAMPAIGN_RANKING, RecipeType::PersonalizedRanking),
    ] {
        assert!(
            registry::register_campaign(
                engine,
                Campaign::new(arn, "padded-items", recipe_type, catalog()),
            ),
            "case {arn}: the campaign seam must register the campaign"
        );
    }

    let filters = [
        (
            FILTER_INCLUDE_CHANNEL,
            "INCLUDE ActionID WHERE Actions.CHANNEL IN ($CHANNEL)",
        ),
        (
            FILTER_EXCLUDE_CHANNEL,
            "EXCLUDE ActionID WHERE Actions.CHANNEL IN ($CHANNEL)",
        ),
        (
            FILTER_OTHER_CHANNELS,
            "INCLUDE ActionID WHERE Actions.CHANNEL NOT IN ($CHANNEL)",
        ),
        (
            FILTER_CHANNEL_EQUALS,
            "INCLUDE ActionID WHERE Actions.CHANNEL = $CHANNEL",
        ),
        (
            FILTER_FROM_VALUE,
            "INCLUDE ActionID WHERE Actions.VALUE >= $VALUE",
        ),
        (
            FILTER_VALUE_EQUALS,
            "INCLUDE ActionID WHERE Actions.VALUE = $VALUE",
        ),
        (
            FILTER_INCLUDE_GENRE,
            "INCLUDE ItemID WHERE Items.GENRE IN ($GENRE)",
        ),
    ];
    for (arn, expression) in filters {
        assert_eq!(
            registry::register_filter(engine, arn, expression),
            Ok(true),
            "case {arn}: the filter seam must accept {expression:?}"
        );
    }
    emulator
}

/// What a row's bound value keeps, over a stored Actions entry.
type Retains = fn(&Action) -> bool;

/// What a row's bound value keeps, over a stored Items entry.
type RetainsItem = fn(&Item) -> bool;

/// One Items row: its name, the `filterValues` it sends and what that selects.
type ItemRow = (&'static str, Value, RetainsItem);

/// One Actions row: the form the request writes, the filter it names and which stored
/// actions that combination keeps.
struct Row {
    case: &'static str,
    filter: &'static str,
    filter_values: Value,
    retains: Retains,
    /// Whether the row's bound value is text no stored action holds, so an `INCLUDE`
    /// expression over it keeps nothing. Every other row must select a non-empty subset,
    /// which is what makes the assertion below bite.
    selects_nothing: bool,
}

/// The ids `/action-recommendations` reports under `filter`, bound to `filter_values`,
/// sorted.
async fn selected_actions(emulator: &Emulator, filter: &str, filter_values: Value) -> Vec<String> {
    let response = emulator
        .ok(
            ACTION_RECOMMENDATIONS,
            json!({
                "campaignArn": CAMPAIGN_ACTIONS,
                "userId": "user-padded",
                // The whole catalog, so the response shows exactly what the bound filter
                // removed rather than what `numResults` truncated.
                "numResults": ACTION_CATALOG_SIZE,
                "filterArn": filter,
                "filterValues": filter_values,
            }),
        )
        .await;
    let mut returned = ids(&response, "actionList", "actionId");
    returned.sort();
    returned
}

/// Every form the rule covers over a stored Actions column, with the subset each selects.
///
/// The JSON string a row sends is what a client writes once JSON escaping is undone: the
/// documented `"CHANNEL": "\" Email\""` arrives at the handler as `" Email"`, quote
/// characters included.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a quoted value naming a stored text padded in front",
            filter: FILTER_INCLUDE_CHANNEL,
            filter_values: json!({ "CHANNEL": "\" Email\"" }),
            retains: |action| on_channel(action, " Email"),
            selects_nothing: false,
        },
        Row {
            case: "the same quoted value with its JSON escaping left in",
            filter: FILTER_INCLUDE_CHANNEL,
            filter_values: json!({ "CHANNEL": "\\\" Email\\\"" }),
            retains: |action| on_channel(action, " Email"),
            selects_nothing: false,
        },
        Row {
            case: "a quoted value naming a stored text padded behind",
            filter: FILTER_INCLUDE_CHANNEL,
            filter_values: json!({ "CHANNEL": "\"Email \"" }),
            retains: |action| on_channel(action, "Email "),
            selects_nothing: false,
        },
        Row {
            case: "a quoted value naming a stored text padded at both ends",
            filter: FILTER_INCLUDE_CHANNEL,
            filter_values: json!({ "CHANNEL": "\" Email \"" }),
            retains: |action| on_channel(action, " Email "),
            selects_nothing: false,
        },
        Row {
            case: "a quoted value naming a stored text padded with a tab",
            filter: FILTER_INCLUDE_CHANNEL,
            filter_values: json!({ "CHANNEL": "\"\tEmail\"" }),
            retains: |action| on_channel(action, "\tEmail"),
            selects_nothing: false,
        },
        Row {
            case: "a quoted value naming the unpadded stored text",
            filter: FILTER_INCLUDE_CHANNEL,
            filter_values: json!({ "CHANNEL": "\"Email\"" }),
            retains: |action| on_channel(action, "Email"),
            selects_nothing: false,
        },
        Row {
            case: "the bare form of that same unpadded text",
            filter: FILTER_INCLUDE_CHANNEL,
            filter_values: json!({ "CHANNEL": "Email" }),
            retains: |action| on_channel(action, "Email"),
            selects_nothing: false,
        },
        Row {
            case: "the bare form written with whitespace around it",
            filter: FILTER_INCLUDE_CHANNEL,
            filter_values: json!({ "CHANNEL": " Email " }),
            retains: |action| on_channel(action, "Email"),
            selects_nothing: false,
        },
        Row {
            case: "a quoted value naming an unpadded one of several stored values",
            filter: FILTER_INCLUDE_CHANNEL,
            filter_values: json!({ "CHANNEL": "\"App\"" }),
            retains: |action| on_channel(action, "App"),
            selects_nothing: false,
        },
        Row {
            case: "two quoted values, one padded and one not",
            filter: FILTER_INCLUDE_CHANNEL,
            filter_values: json!({ "CHANNEL": "\" Email\",\"Push\"" }),
            retains: |action| on_channel(action, " Email") || on_channel(action, "Push"),
            selects_nothing: false,
        },
        Row {
            case: "a quoted value padded more than any stored text is",
            filter: FILTER_INCLUDE_CHANNEL,
            filter_values: json!({ "CHANNEL": "\"  Email\"" }),
            retains: |action| on_channel(action, "  Email"),
            selects_nothing: true,
        },
        Row {
            case: "EXCLUDE bound to a padded quoted value",
            filter: FILTER_EXCLUDE_CHANNEL,
            filter_values: json!({ "CHANNEL": "\" Email\"" }),
            retains: |action| !on_channel(action, " Email"),
            selects_nothing: false,
        },
        Row {
            case: "NOT IN bound to a padded quoted value",
            filter: FILTER_OTHER_CHANNELS,
            filter_values: json!({ "CHANNEL": "\" Email\"" }),
            retains: |action| !on_channel(action, " Email"),
            selects_nothing: false,
        },
        Row {
            case: "equality bound to a padded quoted value",
            filter: FILTER_CHANNEL_EQUALS,
            filter_values: json!({ "CHANNEL": "\" Email\"" }),
            retains: |action| on_channel(action, " Email"),
            selects_nothing: false,
        },
        Row {
            case: "equality bound to the unpadded text",
            filter: FILTER_CHANNEL_EQUALS,
            filter_values: json!({ "CHANNEL": "\"Email\"" }),
            retains: |action| on_channel(action, "Email"),
            selects_nothing: false,
        },
        // A quantity is read past the whitespace around it, so a padded stored number
        // answers a comparison exactly as its unpadded spelling does.
        Row {
            case: "an ordering comparison over padded stored numbers",
            filter: FILTER_FROM_VALUE,
            filter_values: json!({ "VALUE": "6" }),
            retains: |action| value(action) >= 6,
            selects_nothing: false,
        },
        Row {
            case: "equality against a padded stored number",
            filter: FILTER_VALUE_EQUALS,
            filter_values: json!({ "VALUE": "4" }),
            retains: |action| value(action) == 4,
            selects_nothing: false,
        },
        Row {
            case: "equality against an unpadded stored number",
            filter: FILTER_VALUE_EQUALS,
            filter_values: json!({ "VALUE": "6" }),
            retains: |action| value(action) == 6,
            selects_nothing: false,
        },
    ]
}

#[tokio::test]
async fn action_recommendations_compare_a_stored_value_as_the_catalog_stores_it() {
    let emulator = seeded();
    let stored = action_catalog();

    for row in rows() {
        let expected: Vec<String> = stored
            .iter()
            .filter(|action| (row.retains)(action))
            .map(|action| action.action_id.clone())
            .collect();
        assert_eq!(
            expected.is_empty(),
            row.selects_nothing,
            "case {}: the row's own expectation about what it selects must hold, got \
             {expected:?}",
            row.case
        );
        assert!(
            expected.len() < stored.len(),
            "case {}: the row must select a strict subset of the catalog, got {expected:?}",
            row.case
        );

        let returned = selected_actions(&emulator, row.filter, row.filter_values).await;
        let mut sorted_expected = expected.clone();
        sorted_expected.sort();
        assert_eq!(
            returned, sorted_expected,
            "case {}: the action list must hold exactly the actions whose stored text the \
             bound value is, got {returned:?}",
            row.case
        );
    }
}

#[tokio::test]
async fn a_padded_stored_value_is_selected_by_the_text_it_stores_and_by_nothing_else() {
    let emulator = seeded();
    let stored = action_catalog();

    // One padded form per row, each named by the quoted request form that IS its stored
    // text and by the quoted form that is only its trimmed text: the first selects the
    // actions storing it, the second cannot.
    let forms: [(&str, &str); 4] = [
        ("padded in front", " Email"),
        ("padded behind", "Email "),
        ("padded at both ends", " Email "),
        ("padded with a tab", "\tEmail"),
    ];

    for (case, padded) in forms {
        let exact: Vec<String> = stored
            .iter()
            .filter(|action| on_channel(action, padded))
            .map(|action| action.action_id.clone())
            .collect();
        assert!(
            !exact.is_empty(),
            "case {case}: the catalog must store the padded text {padded:?}"
        );

        let selected_by_exact = selected_actions(
            &emulator,
            FILTER_INCLUDE_CHANNEL,
            json!({ "CHANNEL": format!("\"{padded}\"") }),
        )
        .await;
        let mut sorted_exact = exact.clone();
        sorted_exact.sort();
        assert_eq!(
            selected_by_exact, sorted_exact,
            "case {case}: the quoted form naming the stored text must select the actions \
             storing it, got {selected_by_exact:?}"
        );

        let selected_by_trimmed = selected_actions(
            &emulator,
            FILTER_INCLUDE_CHANNEL,
            json!({ "CHANNEL": format!("\"{}\"", padded.trim()) }),
        )
        .await;
        for action_id in &exact {
            assert!(
                !selected_by_trimmed.contains(action_id),
                "case {case}: {action_id} stores {padded:?}, which {:?} is not, yet it was \
                 selected: {selected_by_trimmed:?}",
                padded.trim()
            );
        }
    }
}

#[tokio::test]
async fn every_operation_reading_an_items_filter_compares_the_stored_text() {
    let emulator = seeded();
    let stored = catalog();
    // Every id the catalog holds, so a ranking shows exactly what the filter removed.
    let input_list: Vec<String> = stored.iter().map(|item| item.item_id.clone()).collect();

    // The rows differ in where the named text carries whitespace and in the request form
    // that names it; each is driven through BOTH Items operations.
    let rows: [ItemRow; 5] = [
        (
            "a quoted value naming a text padded in front",
            json!({ "GENRE": "\" Comedy\"" }),
            |item| in_genre(item, " Comedy"),
        ),
        (
            "a quoted value naming a text padded behind",
            json!({ "GENRE": "\"Comedy \"" }),
            |item| in_genre(item, "Comedy "),
        ),
        (
            "a quoted value naming the unpadded text",
            json!({ "GENRE": "\"Comedy\"" }),
            |item| in_genre(item, "Comedy"),
        ),
        (
            "the bare form of the unpadded text",
            json!({ "GENRE": "Comedy" }),
            |item| in_genre(item, "Comedy"),
        ),
        (
            "a quoted value naming an unpadded one of several stored values",
            json!({ "GENRE": "\"Drama\"" }),
            |item| in_genre(item, "Drama"),
        ),
    ];

    for (case, filter_values, retains) in rows {
        let mut expected: Vec<String> = stored
            .iter()
            .filter(|item| retains(item))
            .map(|item| item.item_id.clone())
            .collect();
        expected.sort();
        assert!(
            !expected.is_empty() && expected.len() < stored.len(),
            "case {case}: the row must select a strict, non-empty subset, got {expected:?}"
        );

        let recommendations = emulator
            .ok(
                RECOMMENDATIONS,
                json!({
                    "campaignArn": CAMPAIGN_USER,
                    "userId": "user-padded-items",
                    "numResults": CATALOG_SIZE,
                    "filterArn": FILTER_INCLUDE_GENRE,
                    "filterValues": filter_values.clone(),
                }),
            )
            .await;
        let mut returned = ids(&recommendations, "itemList", "itemId");
        returned.sort();
        assert_eq!(
            returned, expected,
            "case {case}: GetRecommendations must keep exactly the entries whose stored \
             text the bound value is, got {returned:?}"
        );

        let ranking = emulator
            .ok(
                PERSONALIZE_RANKING,
                json!({
                    "campaignArn": CAMPAIGN_RANKING,
                    "userId": "user-padded-items",
                    "inputList": input_list.clone(),
                    "filterArn": FILTER_INCLUDE_GENRE,
                    "filterValues": filter_values,
                }),
            )
            .await;
        let mut ranked = ids(&ranking, "personalizedRanking", "itemId");
        ranked.sort();
        assert_eq!(
            ranked, expected,
            "case {case}: GetPersonalizedRanking must keep the same entries, got {ranked:?}"
        );
    }
}

/// The dataset group the interaction suite's campaigns are fitted to, and the group its
/// one event tracker belongs to.
const GROUP: &str = "arn:aws:personalize:us-east-1:000000000000:dataset-group/padded-rows";

/// The tracking id the interaction suite records through.
const TRACKING_ID: &str = "tracker-padded-rows";

/// The user the recorded interactions name, and the user those requests personalize for.
const INTERACTION_USER: &str = "user-padded-interaction";

/// The interaction column the recorded rows carry a padded value under — a name no
/// interaction row DERIVES, so the record's own `properties` reach a column of that name.
const COLUMN_SURFACE: &str = "SURFACE";

/// The padded text both recorded rows store under [`COLUMN_SURFACE`].
const PADDED_SURFACE: &str = " Email";

/// The instant both records carry, in the Unix seconds their member holds. Fixed, so
/// nothing here depends on the wall clock.
const INSTANT_SECONDS: i64 = 1_764_000_000;

/// One interaction stream, as this suite drives it.
struct Stream {
    name: &'static str,
    slug: &'static str,
    route: &'static str,
    campaign: &'static str,
    list: &'static str,
    id_member: &'static str,
    /// The entry the one recorded row of this stream is about.
    entity_id: &'static str,
}

/// The item-interaction stream, read by `GetRecommendations`.
const ITEM_STREAM: Stream = Stream {
    name: "item interactions",
    slug: "items",
    route: RECOMMENDATIONS,
    campaign: "arn:aws:personalize:us-east-1:000000000000:campaign/padded-rows-items",
    list: "itemList",
    id_member: "itemId",
    entity_id: "item-0",
};

/// The action-interaction stream, read by `GetActionRecommendations`.
const ACTION_STREAM: Stream = Stream {
    name: "action interactions",
    slug: "actions",
    route: ACTION_RECOMMENDATIONS,
    campaign: "arn:aws:personalize:us-east-1:000000000000:campaign/padded-rows-actions",
    list: "actionList",
    id_member: "actionId",
    entity_id: "action-0",
};

/// The filter ARN this suite registers a stream's expression under.
fn interaction_filter(stream: &Stream) -> String {
    format!(
        "arn:aws:personalize:us-east-1:000000000000:filter/padded-rows-{}",
        stream.slug
    )
}

#[tokio::test]
async fn an_interaction_clause_compares_the_text_the_recorded_row_holds() {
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

    // Both campaigns were fitted BEFORE anything is recorded, the way `CreateCampaign`
    // records the instant of the solution version it deploys.
    let fitted_at = SystemTime::now();
    assert!(
        registry::register_campaign(
            engine,
            Campaign::new(
                ITEM_STREAM.campaign,
                "padded-rows-items",
                RecipeType::UserPersonalization,
                catalog(),
            )
            .fitted_to(GROUP, fitted_at),
        ),
        "the campaign seam must register the Items campaign"
    );
    assert!(
        registry::register_campaign(
            engine,
            Campaign::new_actions(
                ACTION_STREAM.campaign,
                "padded-rows-actions",
                action_catalog(),
            )
            .fitted_to(GROUP, fitted_at),
        ),
        "the campaign seam must register the Actions campaign"
    );
    for (stream, subject, dataset) in [
        (&ITEM_STREAM, "ItemID", "Interactions"),
        (&ACTION_STREAM, "ActionID", "Action_Interactions"),
    ] {
        let expression =
            format!("INCLUDE {subject} WHERE {dataset}.{COLUMN_SURFACE} IN (${COLUMN_SURFACE})");
        assert_eq!(
            registry::register_filter(engine, interaction_filter(stream), &expression),
            Ok(true),
            "case {}: the filter seam must accept {expression:?}",
            stream.name
        );
    }

    // One interaction per stream, each carrying the padded text under its own column.
    emulator
        .ingest(
            "/events",
            json!({
                "trackingId": TRACKING_ID,
                "sessionId": format!("session-{INTERACTION_USER}"),
                "userId": INTERACTION_USER,
                "eventList": [{
                    "eventId": "padded-row-event",
                    "eventType": "watch",
                    "sentAt": INSTANT_SECONDS,
                    "itemId": ITEM_STREAM.entity_id,
                    "properties": json!({ COLUMN_SURFACE: PADDED_SURFACE }).to_string(),
                }],
            }),
        )
        .await;
    emulator
        .ingest(
            "/action-interactions",
            json!({
                "trackingId": TRACKING_ID,
                "actionInteractions": [{
                    "eventId": "padded-row-action-interaction",
                    "actionId": ACTION_STREAM.entity_id,
                    "sessionId": format!("session-{INTERACTION_USER}"),
                    "userId": INTERACTION_USER,
                    "eventType": "Taken",
                    "timestamp": INSTANT_SECONDS,
                    "properties": json!({ COLUMN_SURFACE: PADDED_SURFACE }).to_string(),
                }],
            }),
        )
        .await;

    // The quoted form naming the text the row holds selects the entry that interaction is
    // about; the form naming only its trimmed text selects nothing, because no recorded
    // row holds that text.
    let bindings: [(&str, String, bool); 3] = [
        (
            "the quoted text the row holds",
            format!("\"{PADDED_SURFACE}\""),
            true,
        ),
        (
            "the quoted trimmed text",
            format!("\"{}\"", PADDED_SURFACE.trim()),
            false,
        ),
        (
            "the bare form, which the request side trims",
            PADDED_SURFACE.to_string(),
            false,
        ),
    ];

    for stream in [&ITEM_STREAM, &ACTION_STREAM] {
        for (case, raw, selects) in &bindings {
            let response = emulator
                .ok(
                    stream.route,
                    json!({
                        "campaignArn": stream.campaign,
                        "userId": INTERACTION_USER,
                        "numResults": CATALOG_SIZE.max(ACTION_CATALOG_SIZE),
                        "filterArn": interaction_filter(stream),
                        "filterValues": { COLUMN_SURFACE: raw },
                    }),
                )
                .await;
            let returned = ids(&response, stream.list, stream.id_member);
            let expected: Vec<String> = if *selects {
                vec![stream.entity_id.to_string()]
            } else {
                Vec::new()
            };
            assert_eq!(
                returned, expected,
                "case {case} on {}: an interaction clause must compare the text the \
                 recorded row holds, got {returned:?}",
                stream.name
            );
        }
    }
}
