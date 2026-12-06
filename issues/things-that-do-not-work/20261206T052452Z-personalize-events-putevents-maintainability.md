Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: e14ca395aac5e1aad60bfe1ef7948ccc8cf51b72

# The event-stream ingestion pass (validate-whole-batch, generate-or-reuse eventId, claim-or-skip, push) is implemented twice

_Filed: 2026-12-06T05:24:52Z_
_Operation: PutEvents | Class: maintainability_

> _Note: this issue was identified against the code base at commit `e14ca395aac5e1aad60bfe1ef7948ccc8cf51b72`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`crate::state` says it exists so the handlers share one implementation of each rule they have in common, and it does that for the three metadata puts (all of `PutItems`/`PutUsers`/`PutActions` is `put_metadata_records`). The two event-stream puts instead carry the pass twice: `put_events.rs` and `put_action_interactions.rs` each write (1) the "validate every record before storing any of it" loop over `parse_properties(<member>, raw, true)`, and (2) the store loop that mints an `eventId` with `generate_event_id` when the caller omitted one, skips the record when the claim fails, and pushes it. The two copies are character-for-character the same except for the member label, the per-stream claim/push methods and the record struct, so a change to the shared rule (the de-duplication rule, the generated-id rule, or the validate-before-store rule) has to be made twice and the copies can drift — exactly the drift the state module's doc says it was written to prevent. The rule itself is already expressible once over the per-stream `claim_*`/`push_*` pair that `EventTracker` provides.

## Evidence

The stated intent — `services/.../src/state.rs:8-11`:
```
//! therefore the whole observable surface of the service, and it also holds the few
//! rules the five handlers share — the registry lookups, the `properties` JSON rule and
//! the server-generated event id — so the operation files agree on one implementation
//! of each instead of carrying five copies that can drift apart.
```
Copy 1 — `src/ops/put_events.rs:215-236`:
```
        let mut validated = Vec::with_capacity(input.event_list.len());
        for event in &input.event_list {
            let properties = match event.properties.as_deref() {
                Some(raw) => Some(
                    crate::state::parse_properties("Event.properties", raw, true)
                        .map_err(invalid_input)?,
...
        for (event, properties) in validated {
            let event_id = event
                .event_id
                .clone()
                .unwrap_or_else(|| crate::state::generate_event_id(generated_event_ids));
            if !tracker.claim_event_id(&event_id) {
                continue;
            }
```
Copy 2 — `src/ops/put_action_interactions.rs:217-238`:
```
        let mut validated = Vec::with_capacity(input.action_interactions.len());
        for interaction in &input.action_interactions {
            let properties = match interaction.properties.as_deref() {
                Some(raw) => Some(
                    crate::state::parse_properties("ActionInteraction.properties", raw, true)
                        .map_err(invalid_input)?,
...
        for (interaction, properties) in validated {
            let event_id = interaction
                .event_id
                .clone()
                .unwrap_or_else(|| crate::state::generate_event_id(generated_event_ids));
            if !tracker.claim_action_interaction_event_id(&event_id) {
                continue;
            }
```
Contrast with the metadata puts, where the same kind of pass lives once: `src/state.rs:601-684 put_metadata_records`, called from `put_items.rs:190`, `put_users.rs:189` and `put_actions.rs:192`.

Tests that pin both copies and must stay unchanged: `tests/all/ingestion.rs:795 an_event_id_identifies_one_event_and_an_omitted_one_is_generated`, `ingestion.rs:933 an_action_interaction_id_identifies_one_interaction_too`, `ingestion.rs:982 the_two_streams_of_a_tracker_de_duplicate_independently`, `ingestion.rs:427 a_batch_with_one_unusable_record_ingests_none_of_it`, `ingestion.rs:2797 a_reserved_keyword_in_any_record_of_a_batch_refuses_the_whole_batch` (both `EVENT_STREAM_ROUTES`, ingestion.rs:2535) and `ingestion.rs:1560`/`1679` for the retention/forget behaviour.

## Steps to Reproduce

1. Open `src/ops/put_events.rs:215-255` and `src/ops/put_action_interactions.rs:217-252` side by side: the validate-then-store pass is the same code twice.
2. Change the shared rule in one copy only (e.g. stop minting an id for an omitted `eventId`): the other stream keeps the old behaviour, and the two streams now disagree on a rule both `Event$eventId` and `ActionInteraction$eventId` state identically.
3. Compare with the metadata side, where `src/state.rs:601 put_metadata_records` holds the one implementation the three handlers call.
