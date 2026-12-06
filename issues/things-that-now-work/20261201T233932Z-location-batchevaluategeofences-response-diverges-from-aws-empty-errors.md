Issue-Source: trace-sweep-divergence
Issue-Trace: location-geofence-evaluate-out-of-range-latitude
Issue-Step: task#3
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: location-geofence-evaluate-out-of-range-latitude location-geofence-evaluate-partial-batch-refuses-out-of-range-entry location-geofence-evaluate-positions-and-dead-collection
Issue-Shape-Id: com.amazonaws.location#LocationService
Issue-Key: location|BatchEvaluateGeofences|2xx->2xx|$
Issue-Key: location|BatchEvaluateGeofences|2xx->2xx|$.Errors[*].Error.Message
Issue-Commit: 8e24914b41b65992fec7641fbace73a770871740

# location BatchEvaluateGeofences response diverges from AWS: empty Errors emitted and per-entry range-refusal wording

> _Note: this issue was identified against the code base at commit `8e24914b41b65992fec7641fbace73a770871740`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
BatchEvaluateGeofences

## Description
TWO net-new root causes in the BatchEvaluateGeofences response body, both on the same operation of the location service. Both must be closed before this issue is submitted.

Cause 1 of 2 — the `Errors` member is emitted as an empty list instead of being omitted when every update in the batch is accepted. Fixture location-geofence-evaluate-out-of-range-latitude step task#3 (also reproduced by location-geofence-evaluate-partial-batch-refuses-out-of-range-entry#task#4 and location-geofence-evaluate-positions-and-dead-collection#task#4).
AWS: Smithy: BatchEvaluateGeofences POST /geofencing/v0/collections/{CollectionName}/positions, success code 200; output shape BatchEvaluateGeofencesResponse has the single member Errors -> BatchEvaluateGeofencesErrorList, marked @required. Despite that @required marking, the recorded wire behavior for a batch in which no DevicePositionUpdate is refused is an HTTP 200 whose JSON body is the empty object `{}` — Amazon Location does not serialize the member at all when it has no entries (recorded behavior only; the model states the requirement but the recording states the serialization). The member appears only once at least one entry was refused, and then it carries exactly the refused entries. Hypothesis: the service's JSON serializer suppresses empty collections, so @required is satisfied structurally but not on the wire.
Emulator: answers HTTP 200 with body `{"Errors": []}` for the same fully accepted batch — the member is always present, with an empty array when nothing was refused.
Why: a client distinguishing "nothing was refused" from "some entries were refused" by member presence (the standard AWS-JSON idiom of testing whether the key exists, which generated SDKs expose as an absent/None field versus an empty list) sees a present-but-empty collection where AWS sends nothing. SDK round-trip and body-equality assertions over the success response also fail, and tooling that logs "Errors returned" on key presence reports a refusal that never happened.
Fix: the BatchEvaluateGeofences output serialization in the location service crate — the handler returns an always-populated Vec, so the response must omit `Errors` when it is empty (make it optional/skip-if-empty at serialization rather than emitting `[]`), while continuing to emit it with the full entry list whenever at least one update was refused.
Traces: location-geofence-evaluate-out-of-range-latitude#task#3, location-geofence-evaluate-partial-batch-refuses-out-of-range-entry#task#4, location-geofence-evaluate-positions-and-dead-collection#task#4. Emitting code: services/service-com-amazonaws-location-locationservice/src/ops/batch_evaluate_geofences.rs lines 209-210 and 277 (`let mut errors = Vec::new()` ... `Ok(BatchEvaluateGeofencesOutput { errors })`).

Cause 2 of 2 — a per-entry out-of-range coordinate refusal uses the crate-wide WGS 84 domain sentence instead of the sentence this operation emits. Fixture location-geofence-evaluate-out-of-range-latitude step task#4 (also reproduced by location-geofence-evaluate-partial-batch-refuses-out-of-range-entry#task#3).
AWS: Smithy: the call still answers 200; each refused update is reported per entry in `Errors` as BatchEvaluateGeofencesError{DeviceId, SampleTime, Error: BatchItemError{Code, Message}}. DevicePositionUpdate$Position targets Position (list of Double, @length 2..2, @sensitive, documented "WGS 84 format: [X or longitude, Y or latitude]"); the model puts no @range on its members, so the domain bounds and the sentence stating them are recorded behavior only. The recording shows Code "ValidationError" and Message "latitude range should be between -90 and 90 degrees". In that sentence "range should be between", "and" and the trailing "degrees" are FIXED text; the only substituted parts are the axis name ("latitude"/"longitude", chosen by which of the two Position values left its domain) and that axis's two domain bounds (±90 for latitude, ±180 for longitude, which are constants). The submitted coordinate never appears, because Position is @sensitive.
Emulator: same 200, same per-entry keying (DeviceId, SampleTime) and same Code "ValidationError", but Message reads "latitude must be between -90 and 90 degrees" — the shared `must be between` sentence, which is the wording AWS uses for BatchUpdateDevicePosition, not for BatchEvaluateGeofences.
Why: for a partially refused batch the call itself succeeds, so the per-entry Message is the whole diagnosis a caller gets for the dropped update. A client or operator tool that matches or surfaces the service's sentence to classify the refusal sees text AWS never emits for this operation, so a correctly refused update is reported with an unrecognised reason.
Fix: the BatchEvaluateGeofences handler's per-entry position validation in the location service crate — it must not reuse the crate-wide WGS 84 domain sentence shared with BatchUpdateDevicePosition; give this operation its own "<axis> range should be between <lo> and <hi> degrees" template, keeping the axis name and that axis's bounds as the only substituted parts and keeping the submitted coordinate out of the text. Related OPEN issue 20261201T020823Z-location-batchevaluategeofences-per-entry-coordinate-range-refusals-use.md describes the same wording fault from the BEHAVIORAL corpus, but it carries no wire replay key, so it does not cover these fixture steps; related open issue 20261127T194142Z-location-batchputgeofence-per-entry-validationerror-messages-are-re.md covers BatchPutGeofence's different per-entry sentences and does not cover this one either.
Traces: location-geofence-evaluate-out-of-range-latitude#task#4, location-geofence-evaluate-partial-batch-refuses-out-of-range-entry#task#3. Emitting code: services/service-com-amazonaws-location-locationservice/src/ops/batch_evaluate_geofences.rs lines 215-236 (the per-entry `crate::state::wgs84_position` call whose `Err(why)` string becomes BatchItemError.Message) and services/service-com-amazonaws-location-locationservice/src/state.rs (`wgs84_position` / `outside_wgs84_domain`, which formats "{axis} must be between {-bound} and {bound} degrees").

## Evidence
Replayed against the emulator booted from this checkout (trace set simparity-wire-aws-v1); emulator_up=true, so both divergences are the emulator answering, not a transport failure.

Cause 1 of 2 — fixture location-geofence-evaluate-out-of-range-latitude, step task#4... (representative step task#3), operation BatchEvaluateGeofences, expected HTTP 200 / actual HTTP 200:
  $: value_mismatch — expected {} , got {'Errors': []}
Same cluster, same divergence, on location-geofence-evaluate-partial-batch-refuses-out-of-range-entry#task#4 and location-geofence-evaluate-positions-and-dead-collection#task#4. Three independent fixtures agree that a fully accepted batch answers with an empty JSON object, so the absent member is the requirement and `[]` is the defect.

Cause 2 of 2 — fixture location-geofence-evaluate-out-of-range-latitude, step task#4, operation BatchEvaluateGeofences, expected HTTP 200 / actual HTTP 200:
  $.Errors[0].Error.Message: value_mismatch — expected 'latitude range should be between -90 and 90 degrees', got 'latitude must be between -90 and 90 degrees'
Same cluster on location-geofence-evaluate-partial-batch-refuses-out-of-range-entry#task#3. The status (200), the per-entry keying and Error.Code ('ValidationError') all match; only the sentence diverges, and it diverges in its FIXED text ("range should be between" vs "must be between"), not in a substituted value — the axis name and the ±90 bounds are already correct.

## Steps to Reproduce
1. Clone this checkout and boot the emulator from it.
2. Replay the wire fixture corpus (trace set simparity-wire-aws-v1) and look at fixture location-geofence-evaluate-out-of-range-latitude, steps task#3 and task#4.
3. By hand: CreateGeofenceCollection with a fresh name, then PutGeofence a simple polygon into it.
4. Cause 1 — call BatchEvaluateGeofences on that collection with DevicePositionUpdates in which EVERY entry has a valid WGS 84 Position ([longitude, latitude] inside [-180,180] x [-90,90]), each with its own DeviceId and SampleTime. The call returns HTTP 200. Compare the raw response body with AWS's `{}`: the emulator sends `{"Errors": []}`, i.e. the member is present and empty instead of omitted.
5. Cause 2 — call BatchEvaluateGeofences on the same collection with one update whose Position latitude is outside [-90, 90] (e.g. [-104.98, 90.5]). The call returns HTTP 200 with one entry in Errors, correctly keyed by DeviceId and SampleTime and with Code 'ValidationError'. Compare Error.Message with 'latitude range should be between -90 and 90 degrees' — the emulator answers 'latitude must be between -90 and 90 degrees'. Repeat with an out-of-domain longitude (e.g. [181.5, 39.74]) to see the same substitution on the other axis ('longitude range should be between -180 and 180 degrees' expected).
6. For contrast, send the same out-of-domain latitude through BatchUpdateDevicePosition on a tracker: there AWS's sentence IS 'latitude must be between -90 and 90 degrees', so the fix must change only BatchEvaluateGeofences' wording and leave BatchUpdateDevicePosition's alone.
7. Re-replay location-geofence-evaluate-out-of-range-latitude#task#3 and #task#4, plus location-geofence-evaluate-partial-batch-refuses-out-of-range-entry#task#3 and #task#4 and location-geofence-evaluate-positions-and-dead-collection#task#4, to confirm both causes are closed.
