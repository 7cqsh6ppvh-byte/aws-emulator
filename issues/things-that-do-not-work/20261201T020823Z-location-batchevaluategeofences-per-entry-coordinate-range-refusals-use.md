Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: location.batch-evaluate-geofences-refusal-names-its-device-and-sample-time location.batch-evaluate-geofences-rejects-every-out-of-range-position
Issue-Shape-Id: com.amazonaws.location#LocationService
Issue-Key: location.batch-evaluate-geofences-refusal-names-its-device-and-sample-time|run#13|AssertionError|assert (only["Error"]["Code"], only["Error"]["Message"]) == (
Issue-Key: location.batch-evaluate-geofences-rejects-every-out-of-range-position|run#14|AssertionError|assert (east["Error"]["Code"], east["Error"]["Message"]) == (
Issue-Commit: 52228c4e1eaa763dda1cf77e1aa04b0532b27b7c

# location BatchEvaluateGeofences per-entry coordinate-range refusals use the BatchUpdateDevicePosition sentence instead of its own "range should be between" wording

> _Note: this issue was identified against the code base at commit `52228c4e1eaa763dda1cf77e1aa04b0532b27b7c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
BatchEvaluateGeofences

## Description
ONE net-new root cause, observed on both coordinate axes.

Cause 1 of 1: BatchEvaluateGeofences reports an out-of-range position with the crate's shared WGS 84 domain sentence (`state::outside_wgs84_domain`, "<axis> must be between <lo> and <hi> degrees") instead of the sentence Amazon Location emits for THIS operation ("<axis> range should be between <lo> and <hi> degrees"). Failing check ids: location.batch-evaluate-geofences-refusal-names-its-device-and-sample-time, location.batch-evaluate-geofences-rejects-every-out-of-range-position.

AWS: Smithy: BatchEvaluateGeofences POST /geofencing/v0/collections/{CollectionName}/positions, success 200; each refused update is reported per entry in the required `Errors` member as BatchEvaluateGeofencesError{DeviceId (required), SampleTime (required, date-time, @sensitive), Error: BatchItemError{Code: BatchItemErrorCode, Message: String}}. DevicePositionUpdate$Position targets `Position` (list of Double, @length 2..2, @sensitive) documented as "WGS 84 format: [X or longitude, Y or latitude]"; the model puts no @range on its members, so the coordinate domain and the sentence that states it are the service's own behavior — recorded behavior only for the exact text. The recording shows the call still answers HTTP 200 with the offending update reported per entry as Code "ValidationError" (the BatchItemErrorCode member documented "Input fails to satisfy the constraints specified by the service") and Message:
  - off-range longitude -> "longitude range should be between -180 and 180 degrees"
  - off-range latitude  -> "latitude range should be between -90 and 90 degrees"
In both sentences the ONLY variable parts are the axis name ("longitude"/"latitude", chosen by which of the two Position values is out of domain) and that axis's two domain bounds (±180 / ±90, which are constants); "range should be between", "and" and the trailing "degrees" are fixed text, and the submitted coordinate never appears (Position is @sensitive). This wording is specific to BatchEvaluateGeofences: the recorded BatchUpdateDevicePosition refusal for the same out-of-domain latitude is "latitude must be between -90 and 90 degrees" (asserted by events__location.out-of-range-latitude-update-rejected-and-emits-no-event), so the two operations do NOT share one sentence.

Emulator: the status (200), the per-entry keying (DeviceId, SampleTime) and Error.Code ("ValidationError") all match, but Error.Message reads "latitude must be between -90 and 90 degrees" and "longitude must be between -180 and 180 degrees" — the shared `must be between` sentence, i.e. BatchUpdateDevicePosition's wording emitted for BatchEvaluateGeofences.

Why: for a partially refused batch the call itself succeeds, so the per-entry Message is the entire diagnosis a caller gets about which update was dropped and why. A client, SDK retry wrapper or operator tool that matches or surfaces the service's sentence to classify the refusal sees text AWS never emits for this operation, so a correctly refused update is reported with an unknown reason even though the batch-level shape is right.

Fix: the BatchEvaluateGeofences handler's per-entry position validation in the location service crate — it must not reuse the crate-wide WGS 84 domain sentence shared with BatchUpdateDevicePosition; give BatchEvaluateGeofences its own "<axis> range should be between <lo> and <hi> degrees" template, keeping the axis name and bounds as the only substituted parts and keeping the submitted coordinate out of the text (Position is @sensitive). Related open issue 20261127T194142Z-location-batchputgeofence-per-entry-validationerror-messages-are-re.md covers re-worded per-entry ValidationError messages for BatchPutGeofence (mixed geometry, Circle.Radius) — a different operation and different sentences; it does not cover this one.

Traces: location.batch-evaluate-geofences-rejects-every-out-of-range-position and location.batch-evaluate-geofences-refusal-names-its-device-and-sample-time. Emitting code: services/service-com-amazonaws-location-locationservice/src/ops/batch_evaluate_geofences.rs lines 215-236 (per-entry `crate::state::wgs84_position` call, whose `Err(why)` string becomes BatchItemError.Message) and services/service-com-amazonaws-location-locationservice/src/state.rs lines 949-985 (`wgs84_position` / `outside_wgs84_domain`, which formats "{axis} must be between {-bound} and {bound} degrees").

## Evidence
Check location.batch-evaluate-geofences-rejects-every-out-of-range-position (BatchEvaluateGeofences, HTTP 200 both sides, both offending updates correctly reported one entry each, keyed by the right DeviceId and SampleTime):
  - entry for the update at Position [181.5, 39.74]: expected Error == {'Code': 'ValidationError', 'Message': 'longitude range should be between -180 and 180 degrees'}; got {'Code': 'ValidationError', 'Message': 'longitude must be between -180 and 180 degrees'}.
  - entry for the update at Position [-104.98, 90.5]: expected Message 'latitude range should be between -90 and 90 degrees'.
Check location.batch-evaluate-geofences-refusal-names-its-device-and-sample-time (BatchEvaluateGeofences, HTTP 200, exactly the one invalid update refused, DeviceId and SampleTime both correct): expected Error == {'Code': 'ValidationError', 'Message': 'latitude range should be between -90 and 90 degrees'}; got {'Code': 'ValidationError', 'Message': 'latitude must be between -90 and 90 degrees'}.
In both expected sentences only the axis name and that axis's two domain bounds are substituted; the rest is fixed text. The contrast proving the sentence is per-operation: events__location.out-of-range-latitude-update-rejected-and-emits-no-event asserts the BatchUpdateDevicePosition refusal is 'latitude must be between -90 and 90 degrees', which is exactly the sentence the emulator is (incorrectly) also using for BatchEvaluateGeofences.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay location.batch-evaluate-geofences-rejects-every-out-of-range-position and location.batch-evaluate-geofences-refusal-names-its-device-and-sample-time.
2. CreateGeofenceCollection with a fresh name, then PutGeofence a simple polygon into it.
3. Call BatchEvaluateGeofences on that collection with DevicePositionUpdates containing one update whose Position longitude is outside [-180, 180] (e.g. [181.5, 39.74]) and one whose latitude is outside [-90, 90] (e.g. [-104.98, 90.5]), each with a distinct DeviceId and SampleTime.
4. The call returns HTTP 200. Read Errors[]: both entries are present with the right DeviceId/SampleTime and Code 'ValidationError'. Compare each Error.Message with 'longitude range should be between -180 and 180 degrees' and 'latitude range should be between -90 and 90 degrees' respectively — the emulator answers 'must be between' instead of 'range should be between'.
5. For contrast, send the same out-of-domain latitude through BatchUpdateDevicePosition on a tracker: there AWS's sentence IS 'latitude must be between -90 and 90 degrees', so the fix must change only BatchEvaluateGeofences' wording and leave BatchUpdateDevicePosition's alone.
