Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 8c893f6ff97e340ef9163342cb96905ba2450da8

# A repeated eventId makes PutEvents discard the event from the stored stream, a rule the model confines to model training

_Filed: 2026-12-07T03:19:28Z_
_Operation: PutEvents | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `8c893f6ff97e340ef9163342cb96905ba2450da8`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`PutEvents` (and, by the same code pattern, `PutActionInteractions`) treats a repeated `eventId` as a reason to persist NOTHING for that event: `claim_event_id` returns false and the handler `continue`s, so the second event never reaches `push_event` and no trace of it exists in the store. The rule is justified in three places by a quotation of `Event$eventId`'s documentation that stops at "are not used" — but the model's sentence does not stop there. It reads "Any subsequent events after the first with the same event ID are not used **in model training**", i.e. the model scopes the consequence of a repeated event id to model training, while the handler extends it to ingestion itself.

That matters here because this crate's store is the service's entire observable surface (every operation answers an empty 200 body), and it is read for more than training: the sibling Personalize control-plane crate reads the same ingestion store for dataset export. An event that a caller re-sent with the same id — with a different `itemId`, `eventValue`, `properties` or `sentAt` — is silently lost, and the call still answers 200.

The same truncated quote drives the identical code in `put_action_interactions.rs` (`ActionInteraction$eventId` carries word-for-word the same documentation), so a fix covers both ingestion puts.

## Evidence

Model (smithy_query(query="doc", shape="Event", member="eventId"), identical for shape="ActionInteraction"):
  "Amazon Personalize uses the event ID to distinguish unique events. Any subsequent events after the first with the same event ID are not used in model training."

The crate's quotation of that same sentence, with the qualifier removed:
- services/service-com-amazonaws-personalizeevents-amazonpersonalizeevents/src/ops/put_events.rs:12-16 — "`eventId` — \"If an event ID is not provided, Amazon Personalize generates a unique ID for the event. Amazon Personalize uses the event ID to distinguish unique events. Any subsequent events after the first with the same event ID are not used\": an omitted id is generated, and an id the tracker has already seen is ingested once, not twice."
- src/state.rs:283-287 — "Every event id the ITEM-interaction stream has seen, which is what makes ingestion de-duplicating: \"Amazon Personalize uses the event ID to distinguish unique events. Any subsequent events after the first with the same event ID are not used\" (`smithy_query(query=\"doc\", shape=\"Event\", member=\"eventId\")`)" — the attribution names the exact query whose answer ends "in model training".

The code that drops the record:
- src/ops/put_events.rs:232-237 — `if !tracker.claim_event_id(&event_id) {` / `// An event this tracker already holds under that id: the first one stands, this one is not a second record.` / `continue;` — so `tracker.push_event(...)` at :237 is never reached and nothing is persisted.
- src/ops/put_action_interactions.rs:234-238 — the same `if !tracker.claim_action_interaction_event_id(&event_id) { ... continue; }`.

Why the loss is observable at all:
- src/state.rs:5-8 — "Amazon Personalize Events is a pure ingestion API: every one of its five operations answers an EMPTY 200 body, so the only things a call can be judged by are what it PERSISTS here".
- services/service-com-amazonaws-personalize-amazonpersonalize/src/state/export.rs:37 — `use ::service_com_amazonaws_personalizeevents_amazonpersonalizeevents::state as ingestion;` — the control plane reads this store for dataset export, not only for training.

Test coverage, which pins the drop with the SAME truncated quote as its stated reason:
- tests/all/ingestion.rs:797-799 — "The rule: an id the tracker has already seen is ingested once (\"Any subsequent events after the first with the same event ID are not used\"), and an omitted id is generated." (test `an_event_id_identifies_one_event_and_an_omitted_one_is_generated`, which asserts the replayed batch adds no record at all); `an_action_interaction_id_identifies_one_interaction_too` (ingestion.rs:933) does the same for the other stream.

## Steps to Reproduce

1. Seed a tracker: `engine.state::<PersonalizeEventsState>().lock().register_event_tracker("tracker-1", None)`.
2. POST /events with `{"trackingId":"tracker-1","sessionId":"session-1","eventList":[{"eventId":"e-1","eventType":"click","sentAt":1764000000,"itemId":"item-1"}]}` -> 200, one record stored.
3. POST /events again with the same `eventId` "e-1" but a different payload, e.g. `{"eventId":"e-1","eventType":"watch","sentAt":1764000900,"itemId":"item-2","eventValue":5.0}` -> 200.
4. Read back `state.event_trackers["tracker-1"].events`: it still holds exactly the first record; the second event was discarded from the ingestion stream entirely, although the only consequence the model attaches to a repeated event id is "not used in model training" (smithy_query doc for Event$eventId).
