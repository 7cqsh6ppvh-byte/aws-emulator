Issue-Source: trace-sweep-divergence
Issue-Trace: location-tracker-position-history-and-list-rejections
Issue-Step: task#7
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: location-tracker-position-history-and-list-rejections
Issue-Shape-Id: com.amazonaws.location#LocationService
Issue-Key: location|ListDevicePositions|4xx->2xx|$.fieldList
Issue-Key: location|ListDevicePositions|4xx->2xx|$.message
Issue-Key: location|ListDevicePositions|4xx->2xx|$.reason
Issue-Key: location|ListDevicePositions|4xx->2xx|$headers.x-amzn-errortype
Issue-Key: location|ListDevicePositions|4xx->2xx|status
Issue-Commit: bba635bf700a615e5c6d59f1857912d8652141de

# location ListDevicePositions never refuses invalid input: short Polygon ring and missing tracker both answer 200

> _Note: this issue was identified against the code base at commit `bba635bf700a615e5c6d59f1857912d8652141de`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListDevicePositions

## Description
ListDevicePositions (POST /tracking/v0/trackers/{TrackerName}/list-positions) performs no input validation and no tracker-existence check: both refusal paths that the corpus exercises come back as a normal 200 listing. 2 causes, both on the same operation.

Cause 1 of 2: a FilterGeometry.Polygon ring with fewer than 4 positions is accepted instead of refused.
  AWS: Smithy: ListDevicePositions.FilterGeometry targets TrackingFilterGeometry; TrackingFilterGeometry.Polygon targets LinearRings (@length min 1) whose member LinearRing carries @length min 4 (doc: "A polygon can have between 4 and 1000 vertices."). A ring shorter than that violates the modeled constraint, so AWS refuses with the operation's modeled error ValidationException (@error client, @httpError 400), whose required members are Message (jsonName "message"), Reason (jsonName "reason", ValidationExceptionReason) and FieldList (jsonName "fieldList"). The recorded response is HTTP 400 with reason "FieldValidationFailed" and one fieldList entry. In the message "'Polygon[0]' must have length at least 4", the fixed text is "'<member>' must have length at least <min>"; the variable parts are the offending member path as indexed in the request (Polygon[0] — index 0 because the request's first ring is the short one) and the constraint minimum from the model (4). The fieldList entry's "name" is the full request path to that member, "FilterGeometry.Polygon[0]", and its "message" repeats the same sentence. x-amzn-errortype names the error shape.
  Emulator: answers HTTP 200 with a normal ListDevicePositions listing body; $.message, $.reason, $.fieldList and the x-amzn-errortype header are all absent (replay detail: "status: expected 400, got 200" plus those four keys missing).
  Why: a client that sends a malformed filter polygon gets a successful-looking page instead of a refusal, so the positions it receives were never filtered by the geometry it asked for. Error-handling paths and SDK validation-exception branches are never taken, and callers cannot distinguish "no devices in that polygon" from "that polygon was never applied".
  Fix: the operation's input validation — enforce the LinearRing @length min 4 (and the Polygon @length min 1) on FilterGeometry before the handler builds a page, and emit a ValidationException with Reason=FieldValidationFailed and a FieldList entry naming the indexed member path, through the shared Location ValidationException serializer rather than a hand-written body.
  Traces: location-tracker-position-history-and-list-rejections#task#7.

Cause 2 of 2: ListDevicePositions on a tracker that does not exist answers 200 with an empty-shaped listing instead of 404.
  AWS: recorded behavior only for the error binding — ListDevicePositions' modeled error list in the on-disk model is AccessDeniedException/InternalServerException/ThrottlingException/ValidationException and does not bind ResourceNotFoundException, but the recording shows AWS refusing an unknown tracker with HTTP 404 and a body carrying only "message", matching Location's ResourceNotFoundException shape (@error client, @httpError 404, required Message with jsonName "message"; doc: "The resource that you've entered was not found in your AWS account."). The message's fixed text is "Tracker not found: <TrackerName>." — the trailing period included — with the variable part being the TrackerName taken verbatim from the request path label (the recording's "sim2real-probe-location-trk-missing-c77464ab" is just that run's generated name, not part of the requirement). x-amzn-errortype names the error shape.
  Emulator: answers HTTP 200 and no error body at all ($.message missing, x-amzn-errortype missing) for a tracker name that was never created.
  Why: a caller reading positions from a mistyped or already-deleted tracker gets a successful empty result rather than a not-found refusal, so misconfiguration is silently indistinguishable from an idle tracker; retry/recreate logic keyed on ResourceNotFoundException never fires.
  Fix: the operation's handler/state lookup — resolve TrackerName against tracker state first and return ResourceNotFoundException (404) when it is absent, the same precondition the other tracker-scoped read operations need.
  Traces: location-tracker-position-history-and-list-rejections#task#8.

Related open issues that do NOT cover these steps (neither carries this fixture's replay key): "Location refusal bodies are emulator-authored and omit ValidationException Reason and FieldList" (20261029T234705Z-location-refusal-bodies-are-emulator-authored-and-omit.md) covers the shape of refusals the emulator does emit, whereas here no refusal is emitted at all; "location deletes never purge state, so reads of deleted positions and geofences answer 200 instead of 404" (20261127T194142Z-location-deletes-never-purge-state-so-reads-of.md) covers reads of deleted resources, not a tracker that never existed.

## Evidence
Fixture location-tracker-position-history-and-list-rejections, both steps replayed against the emulator:

Step task#7 (ListDevicePositions with a 3-position FilterGeometry.Polygon ring)
  expected: status 400; $.message = "'Polygon[0]' must have length at least 4"; $.reason = "FieldValidationFailed"; $.fieldList = [{"name": "FilterGeometry.Polygon[0]", "message": "'Polygon[0]' must have length at least 4"}]; header x-amzn-errortype present (shaped, not asserted)
  actual:   status 200; $.message, $.reason, $.fieldList all missing (None); x-amzn-errortype missing
  divergence_key: service=location|ListDevicePositions|status=400->200|keys=$.fieldList,$.message,$.reason,$headers.x-amzn-errortype,status

Step task#8 (ListDevicePositions on a tracker name that was never created)
  expected: status 404; $.message = "Tracker not found: <TrackerName>." (recorded: "Tracker not found: sim2real-probe-location-trk-missing-c77464ab."); header x-amzn-errortype present (shaped, not asserted)
  actual:   status 200; $.message missing (None); x-amzn-errortype missing
  divergence_key: service=location|ListDevicePositions|status=404->200|keys=$.message,$headers.x-amzn-errortype,status

Model evidence: LinearRing = list of Position with @length{min:4}; TrackingFilterGeometry.Polygon = LinearRings @length{min:1}; ValidationException = 400, required Message/Reason/FieldList (jsonName message/reason/fieldList); ResourceNotFoundException = 404, required Message (jsonName message).

## Steps to Reproduce
1. Clone the repo and boot the emulator, then replay fixture location-tracker-position-history-and-list-rejections.
2. Cause 1 — create a tracker, then POST /tracking/v0/trackers/{TrackerName}/list-positions with a FilterGeometry whose Polygon[0] ring holds only 3 positions. Observe HTTP 200 with an Entries listing; AWS answers 400 ValidationException with reason FieldValidationFailed and a fieldList entry for FilterGeometry.Polygon[0] (step task#7).
3. Cause 2 — POST /tracking/v0/trackers/{TrackerName}/list-positions for a TrackerName that was never created. Observe HTTP 200 with no error body; AWS answers 404 with message "Tracker not found: <TrackerName>." (step task#8).
4. Re-replay both steps of the fixture after the fix; both must refuse with the statuses, error types and message templates above.
