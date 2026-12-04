Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: c03305746ae637ea1cf6fcc99b79c32bd9e5d08d

# The interaction-row column rendering is implemented twice in ingested.rs, so the two copies of the same rule can drift

_Filed: 2026-12-01T21:54:25Z_
_Operation: GetActionRecommendations | Class: maintainability_

> _Note: this issue was identified against the code base at commit `c03305746ae637ea1cf6fcc99b79c32bd9e5d08d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`crate::state::ingested` turns an ingested interaction record into the column row a filter clause reads. That rendering is ONE rule — which reserved columns a row derives (`USER_ID`, the entity id column, `TIMESTAMP` as Unix seconds, `EVENT_TYPE`, `IMPRESSION` rendered as the `|`-separated text a Personalize categorical column holds, `RECOMMENDATION_ID`), in that order, with the record's own `properties` merged afterwards through `merge_properties` so a property can never shadow a derived key — and it is written out twice, once for item interactions (`event_columns`) and once for action interactions (`action_interaction_columns`).

The crate itself says the two follow one rule: `action_interaction_columns`'s doc justifies its timestamp choice by pointing at the other copy ("keyed in time by `ActionInteraction$timestamp` for the same reason [`event_columns`] uses `sentAt`"), and both copies are reached from the same `read()` call that every handler of this service enters through `live_view`. Because the rule lives in two bodies, a change to either half — the `|` rendering of `IMPRESSION`, the order in which `merge_properties` is applied, or a reserved column being added to the constant list at the top of the file — silently applies to only one of the two interaction streams: item-interaction filter clauses (`Interactions.<COLUMN>`, read by `GetRecommendations` and `GetPersonalizedRanking`) and action-interaction clauses (`Action_Interactions.<COLUMN>`, read by `GetActionRecommendations`) would then disagree about what a recorded row holds.

The two copies legitimately differ in three inputs only — the entity id column (`ITEM_ID` vs `ACTION_ID`), the timestamp field (`Event$sentAt` vs `ActionInteraction$timestamp`) and `EVENT_VALUE`, which only an item-interaction record carries (`StoredActionInteraction` has no such field, services/service-com-amazonaws-personalizeevents-amazonpersonalizeevents/src/state.rs:253-265). Those are parameters, not a second rule: one builder taking them produces byte-identical maps, so every response and every existing test stays unchanged.

The already-mirrored test pair proves the duplication is observable and that a single rendering is verifiable: `an_event_property_reaches_every_interaction_column_the_row_did_not_derive` and `an_action_interaction_property_reaches_every_column_that_row_did_not_derive` are the same test written twice, once per copy.

## Evidence

Copy 1 — services/service-com-amazonaws-personalizeruntime-amazonpersonalizeruntime/src/state/ingested.rs:361-388:
```
fn event_columns(event: &ingestion::StoredEvent) -> BTreeMap<String, String> {
    let mut columns = BTreeMap::new();
    if let Some(user_id) = &event.user_id {
        columns.insert(USER_ID_COLUMN.to_string(), user_id.clone());
    }
    if let Some(item_id) = &event.item_id {
        columns.insert(ITEM_ID_COLUMN.to_string(), item_id.clone());
    }
    columns.insert(
        TIMESTAMP_COLUMN.to_string(),
        event.sent_at.secs().to_string(),
    );
    columns.insert(EVENT_TYPE_COLUMN.to_string(), event.event_type.clone());
    if let Some(event_value) = event.event_value {
        columns.insert(EVENT_VALUE_COLUMN.to_string(), event_value.to_string());
    }
    if !event.impression.is_empty() {
        columns.insert(IMPRESSION_COLUMN.to_string(), event.impression.join("|"));
    }
    if let Some(recommendation_id) = &event.recommendation_id {
        columns.insert(
            RECOMMENDATION_ID_COLUMN.to_string(),
            recommendation_id.clone(),
        );
    }
    merge_properties(&mut columns, event.properties.as_ref());
    columns
}
```
Copy 2 — the same rule again, src/state/ingested.rs:390-422 (note the doc line, which states the two share one rule):
```
/// The columns of one ingested action-interaction event, keyed in time by
/// `ActionInteraction$timestamp` for the same reason [`event_columns`] uses `sentAt`.
fn action_interaction_columns(
    interaction: &ingestion::StoredActionInteraction,
) -> BTreeMap<String, String> {
    let mut columns = BTreeMap::new();
    if let Some(user_id) = &interaction.user_id {
        columns.insert(USER_ID_COLUMN.to_string(), user_id.clone());
    }
    columns.insert(ACTION_ID_COLUMN.to_string(), interaction.action_id.clone());
    columns.insert(
        TIMESTAMP_COLUMN.to_string(),
        interaction.timestamp.secs().to_string(),
    );
    columns.insert(
        EVENT_TYPE_COLUMN.to_string(),
        interaction.event_type.clone(),
    );
    if !interaction.impression.is_empty() {
        columns.insert(
            IMPRESSION_COLUMN.to_string(),
            interaction.impression.join("|"),
        );
    }
    if let Some(recommendation_id) = &interaction.recommendation_id {
        columns.insert(
            RECOMMENDATION_ID_COLUMN.to_string(),
            recommendation_id.clone(),
        );
    }
    merge_properties(&mut columns, interaction.properties.as_ref());
    columns
}
```
Both copies are entered from ONE place, so every operation of this service reads whichever copy applies to its stream — src/state/ingested.rs:280-300:
```
        for event in &tracker.events {
            ...
            live.interactions.push(Interaction {
                ...
                columns: event_columns(event),
            });
        }
        for interaction in &tracker.action_interactions {
            live.action_interactions.push(Interaction {
                ...
                columns: action_interaction_columns(interaction),
            });
        }
```
reached by `GetActionRecommendations` at src/ops/get_action_recommendations.rs:271-277 (`registry::ingested::live_view(...)` -> `ingested.action_interactions_of(user_id)`), and by the two sibling handlers at src/ops/get_recommendations.rs:309-323 and src/ops/get_personalized_ranking.rs:300-306.

The third input that is genuinely absent on one side, so the shared builder takes it as a parameter — services/service-com-amazonaws-personalizeevents-amazonpersonalizeevents/src/state.rs:253-265: `pub struct StoredActionInteraction { ... }` carries no `event_value` field, where `StoredEvent` (same file, :242) has `pub event_value: Option<f32>`.

Coverage that pins both copies, written twice for the same reason the code is — tests/all/event_propagation.rs:1604 `async fn an_event_property_reaches_every_interaction_column_the_row_did_not_derive()` and tests/all/event_propagation.rs:1727 `async fn an_action_interaction_property_reaches_every_column_that_row_did_not_derive()`; the derived-column asymmetry they pin is explicit in the row cases (`"EVENT_VALUE, for an event that carried no eventValue"`, :1625, and `"EVENT_VALUE, which an action interaction row never derives"`, :1739), plus tests/all/event_propagation.rs:281 and :585 for the two filter paths.

## Steps to Reproduce

1. Read src/state/ingested.rs:361-388 (`event_columns`): the row's derived columns are USER_ID, the entity id, TIMESTAMP (Unix seconds), EVENT_TYPE, EVENT_VALUE, IMPRESSION joined with '|', RECOMMENDATION_ID, then `merge_properties`.
2. Read src/state/ingested.rs:390-422 (`action_interaction_columns`): the same sequence, the same '|' rendering and the same trailing `merge_properties`, with only the entity id column, the timestamp field and the absent EVENT_VALUE differing — and its own doc says it keys time 'for the same reason [`event_columns`] uses `sentAt`'.
3. Read src/state/ingested.rs:280-300: both copies are invoked from the one `read()` every handler enters through `live_view` (src/ops/get_action_recommendations.rs:271-277, src/ops/get_recommendations.rs:309-313, src/ops/get_personalized_ranking.rs:300-304).
4. Observe the drift risk: changing the IMPRESSION rendering, the position of `merge_properties`, or adding a reserved column to the constants at src/state/ingested.rs:60-83 updates only the copy that was edited, so `Interactions.<COLUMN>` and `Action_Interactions.<COLUMN>` clauses would then disagree about what one recorded row holds.
5. Confirm a single parameterised builder is behaviour-preserving and already covered: tests/all/event_propagation.rs:1604 and :1727 assert the same property rule once per copy, and :281 / :585 exercise an item-interaction and an action-interaction filter end to end.
