Issue-Severity: MEDIUM
Issue-Gap-Class: validation
Issue-Commit: e9c4ebfb6d20a7521d69899146597eb46b91fb3c

# PutActionInteractions ingests through any registered tracking id, although the crate states a tracking id serves action interactions only where an Action interactions dataset stands behind it

_Filed: 2026-12-06T22:55:25Z_
_Operation: PutActionInteractions | Class: validation_

> _Note: this issue was identified against the code base at commit `e9c4ebfb6d20a7521d69899146597eb46b91fb3c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`crate::state` states the rule this operation's target check is supposed to apply: ingesting action interactions is a CAPABILITY of what the tracking id names, and "a tracking id serves them only where an Action interactions dataset stands behind it". The handler never asks that question. Its only test is whether the id is a key of `event_trackers`, so EVERY registered tracker ingests an action-interaction stream — including a tracker whose provenance the same module distinguishes: `state.rs` says `CreateDataset` mints "the tracking id of an Action interactions dataset" while `CreateEventTracker` mints "a tracker's", and both land in the one `event_trackers` map through the same `register_event_tracker` seam.

The consequence: a tracking id minted by `CreateEventTracker` for a dataset group that holds no Action interactions dataset answers 200 and persists action-interaction records, where the crate's stated rule makes it the capability fault `ACTION_INTERACTIONS_NOT_SUPPORTED_MESSAGE` (`InvalidInputException`, 400) — the very message the handler already holds for this case but only reaches for an UNregistered id.

The asymmetry is inside this crate: the three metadata puts enforce exactly this class of capability gate on their target (`put_metadata_records` refuses a dataset whose `dataset_type` is not the type the operation's records are, with each put's own wording), and `state.rs` says a dataset carries its `DatasetType` precisely "because a dataset's type is what decides which metadata put it serves". The action-interaction put has the same requirement stated for it and no check implementing it, so the only target fault it can ever report is "not registered at all".

## Evidence

The stated rule — `services/service-com-amazonaws-personalizeevents-amazonpersonalizeevents/src/state.rs:358-366`:
```
/// What `PutActionInteractions` answers for a `trackingId` whose action-interaction
/// stream this service cannot ingest into.
///
/// Ingesting action interactions is a capability of what the tracking id names — a
/// tracking id serves them only where an Action interactions dataset stands behind it —
/// so a tracking id this service cannot ingest that stream through is reported as the
/// capability fault it is (`InvalidInputException`, 400) rather than as a missing
/// resource.
```
and that the registry holds tracking ids of BOTH provenances — `src/state.rs:15-22`:
```
//! A `trackingId` and a `datasetArn` are both minted in the Amazon Personalize control
//! plane, which is a DIFFERENT service (`personalize`), not this one: `CreateDataset`
//! mints the dataset ARN and the tracking id of an Action interactions dataset, and
//! `CreateEventTracker` mints a tracker's. So this crate keeps an explicit registry
//! ... EVERY operation refuses a target that is not in it.
```
(one seam for both, `src/state.rs:709-713 register_event_tracker`; the control plane calls it for a plain event tracker at `services/service-com-amazonaws-personalize-amazonpersonalize/src/ops/create_event_tracker.rs:270`, and for an Action-interactions dataset's tracking id at `.../src/ops/create_dataset.rs:300`).

The code under that rule tests registration only — `src/ops/put_action_interactions.rs:195-202`:
```
        // The target is resolved FIRST, as it is for the metadata puts: ... A tracking id
        // this store can ingest no action-interaction stream through is an INPUT fault, so
        // the refusal is the modelled 400 and its wording states the capability without
        // echoing the id.
        let tracker = event_trackers.get_mut(&input.tracking_id).ok_or_else(|| {
            invalid_input(crate::state::ACTION_INTERACTIONS_NOT_SUPPORTED_MESSAGE)
        })?;
```
The sibling capability gate this crate DOES implement, `src/state.rs:617-624`:
```
    // The records' type against the dataset's: the operation decides the records' type
    // and the `datasetArn` the dataset's, and a dataset that is not of the records' type
    // is not a dataset this put can serve.
    if dataset.dataset_type != Some(records_type) {
        return Err(MetadataPutError::InvalidInput(
            kind.dataset_type_mismatch_message(dataset_arn),
        ));
    }
```
with the reason stated at `src/state.rs:24-27` ("a dataset's type is what decides which metadata put it serves").

Test coverage: `tests/all/tracking_id_refusals.rs:262 an_unusable_tracking_id_is_an_input_fault_worded_the_way_aws_words_it` only ever seeds a tracker with `register_event_tracker(tracking_id, None)` (tracking_id_refusals.rs:128-134) and then asserts the identical `/action-interactions` call is SERVED — i.e. the suite pins that any registered tracker ingests, and nothing pins the capability rule state.rs:361-363 states. No test registers an Action interactions dataset for a tracker.

## Steps to Reproduce

1. Seed the registry the way `tests/all/tracking_id_refusals.rs:128` does, with a tracking id that stands for a plain event tracker and no Action interactions dataset: `register_event_tracker("tracker-1", Some("arn:aws:personalize:us-east-1:123456789012:dataset-group/demo".to_string()))`, and register no dataset of type Action_Interactions (or no dataset at all).
2. POST /action-interactions with `{"trackingId": "tracker-1", "actionInteractions": [{"actionId": "action-1", "sessionId": "session-1", "timestamp": 1764000000.0, "eventType": "Taken"}]}`.
3. Observe HTTP 200 and the record persisted in `event_trackers["tracker-1"].action_interactions`, although `src/state.rs:361-363` says a tracking id serves action interactions only where an Action interactions dataset stands behind it — so the call should have been the capability fault `InvalidInputException` (400) with `ActionInteractions is not supported.`, the message `src/ops/put_action_interactions.rs:201` already holds for this operation.
4. Compare with the metadata side, which does enforce its capability rule: POST /users against an ITEMS dataset ARN is refused 400 (`tests/all/ingestion.rs:2480 a_users_put_against_the_items_dataset_is_refused_and_the_users_dataset_takes_it`), via `src/state.rs:620-624`.
