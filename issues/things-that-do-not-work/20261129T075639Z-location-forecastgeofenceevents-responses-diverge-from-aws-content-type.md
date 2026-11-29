Issue-Source: trace-sweep-divergence
Issue-Trace: location-forecast-geofence-events-unit-system-mismatch
Issue-Step: task#4
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: location-forecast-geofence-events-unit-system-mismatch location-forecast-geofence-events-unknown-collection location-geofence-forecast-mismatched-units-rejected
Issue-Shape-Id: com.amazonaws.location#LocationService
Issue-Key: location|ForecastGeofenceEvents|2xx->2xx|$headers.content-type
Issue-Key: location|ForecastGeofenceEvents|4xx->4xx|$.fieldList[*]
Issue-Key: location|ForecastGeofenceEvents|2xx->2xx|$.ForecastedEvents[*].NearestDistance
Issue-Related: 20261127T194142Z-location-validationexception-messages-use-the-generic-smithy-constraint.md
Issue-Commit: 4af077afd970287feabf2c9bf1d0c8d4273a9cb8

# location ForecastGeofenceEvents responses diverge from AWS: content-type charset, unit-mismatch refusal wording, NearestDistance precision

> _Note: this issue was identified against the code base at commit `4af077afd970287feabf2c9bf1d0c8d4273a9cb8`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ForecastGeofenceEvents

## Description
THREE net-new causes on location ForecastGeofenceEvents, all in how the operation's response is rendered (envelope header, refusal body, numeric payload). The operation itself routes and answers with the right status in every cluster; what diverges is what it puts on the wire.

Shared model basis (Smithy: com.amazonaws.location#LocationService, restJson1; ForecastGeofenceEvents POST /geofencing/v0/collections/{CollectionName}/forecast-geofence-events, success code 200, errors AccessDeniedException 403 / InternalServerException 500 / ResourceNotFoundException 404 / ThrottlingException 429 / ValidationException 400).

Related open issues, none of which covers any cause below: 20261127T194142Z-location-validationexception-messages-use-the-generic-smithy-constraint.md and 20261029T234705Z-location-refusal-bodies-are-emulator-authored-and-omit.md both concern single-member @length/@range constraint refusals (including ForecastGeofenceEvents MaxResults @range 1..20); Cause 2 here is the CROSS-member DistanceUnit/SpeedUnit consistency check, a different refusal with a different recorded body shape. The replay marked none of the three clusters below as owned.

Cause 1 of 3: every 200 ForecastGeofenceEvents response is served without the response charset.
AWS: Smithy declares the service protocol as awsJson/restJson1 over JSON; recorded behavior only for the exact header value — Amazon Location answers a successful ForecastGeofenceEvents with Content-Type 'application/json; charset=utf-8'. The media type and its charset parameter are fixed text; nothing in it comes from the request.
Emulator: answers 200 with Content-Type 'application/json' — the charset parameter is dropped. Status and body are otherwise correct in this cluster.
Why: a client that decodes the body using the charset announced by the response (common in HTTP stacks that honour the Content-Type parameter and otherwise fall back to a platform default such as latin-1 or the OS code page) mis-decodes any non-ASCII text in the payload (geofence ids and geofence property values are free text), and a strict content negotiation or a recorded-response comparison in a client's test suite sees a header AWS never sends.
Emulator component to fix: the location crate's REST/JSON response serializer for this operation's success path — the layer that sets the outgoing Content-Type for restJson1 responses, not the handler's business logic.
Traces: location-forecast-geofence-events-unit-system-mismatch#task#4 (same cluster: location-forecast-geofence-events-unknown-collection#task#4). The same dropped charset also shows up inside Cause 3's cluster.

Cause 2 of 3: the DistanceUnit/SpeedUnit measurement-system refusal is re-worded and carries a fieldList entry AWS does not send.
AWS: Smithy: ForecastGeofenceEventsRequest.DistanceUnit -> DistanceUnit (enum values Kilometers|Miles), SpeedUnit -> SpeedUnit (enum values KilometersPerHour|MilesPerHour). SpeedUnit's own documentation states the rule: "The measurement system must match for DistanceUnit and SpeedUnit; if Kilometers is specified for DistanceUnit, then SpeedUnit must be KilometersPerHour." A request that mixes the two systems is refused 400 ValidationException. Per the recording the message is "'DistanceUnit' must have value Miles when 'SpeedUnit' has value MilesPerHour." — fixed text "' must have value " / " when '" / " has value " / the trailing period, with the two quoted names being the modelled member names and the two values being the enum values taken from the request (so the Kilometers/KilometersPerHour direction substitutes those instead). The recorded body carries NO fieldList entry at index 0 for this check: AWS attributes it to no single member rather than blaming SpeedUnit.
Emulator: refuses with the right status (400) but the message "'SpeedUnit' must measure in the same measurement system as 'DistanceUnit'." — an emulator-authored sentence that quotes neither value and inverts which member is named — and adds fieldList[0] = {name: 'SpeedUnit', message: "'SpeedUnit' must measure in the same measurement system as 'DistanceUnit'."}, an entry the recorded response does not have.
Why: the error message is part of the contract for this error class, so a client that surfaces or asserts on AWS's sentence shows the wrong text, and a client that reads fieldList[].name to highlight the offending input field is pointed at SpeedUnit for a condition AWS reports against DistanceUnit — it will prompt a user to change the field AWS considers acceptable.
Emulator component to fix: this operation's cross-member input validation in the location crate (the unit-consistency check and the ValidationException it builds), not the shared single-member constraint validator.
Traces: location-forecast-geofence-events-unit-system-mismatch#task#5 (same cluster: #task#6 and location-geofence-forecast-mismatched-units-rejected#task#4).

Cause 3 of 3: ForecastedEvents[].NearestDistance is emitted at raw double precision instead of AWS's rounded value.
AWS: Smithy: ForecastedEvent.NearestDistance -> NearestDistance, double, required, @range min 0, documented as "The closest distance from the device's position to the geofence", expressed in the response's DistanceUnit. Recorded behavior only for the precision: AWS reports the distance rounded to three decimal places in the response unit (the recording's value has exactly three decimals). Hypothesis: the service rounds the computed geodesic distance to millimetre resolution for Kilometers before serializing.
Emulator: emits the unrounded result of its own distance computation — a full-precision double with sixteen significant digits, whose value agrees with the recorded one only to within the rounding step. (This cluster's responses also drop the Content-Type charset described in Cause 1.)
Why: a client that compares, hashes, formats or snapshot-tests the forecast payload sees a number of a shape AWS never returns, and any threshold logic expressed at the service's published resolution behaves differently just below a boundary.
Emulator component to fix: the ForecastGeofenceEvents handler's distance computation / response construction in the location crate — round NearestDistance to the service's published resolution where the forecasted events are built, rather than in the serializer.
Traces: location-forecast-geofence-events-unit-system-mismatch#task#7 (same cluster: location-geofence-forecast-mismatched-units-rejected#task#3).

## Evidence
Replay of simparity-wire-aws-v1 against the emulator built from this checkout; 3 net-new clusters, all service 'location', operation ForecastGeofenceEvents, none carrying stub_path or owned_by.

Cause 1 — location-forecast-geofence-events-unit-system-mismatch#task#4, expected status 200, actual 200:
  $headers.content-type: expected 'application/json; charset=utf-8', got 'application/json'.
  Affected (1 more): location-forecast-geofence-events-unknown-collection#task#4.

Cause 2 — location-forecast-geofence-events-unit-system-mismatch#task#5, expected status 400, actual 400 (error code ValidationException on both sides):
  $.message: expected "'DistanceUnit' must have value Miles when 'SpeedUnit' has value MilesPerHour.", got "'SpeedUnit' must measure in the same measurement system as 'DistanceUnit'."
  $.fieldList[0]: expected None (no entry), got {'name': 'SpeedUnit', 'message': "'SpeedUnit' must measure in the same measurement system as 'DistanceUnit'."}.
  In the expected message the fixed text is "' must have value ", " when '", " has value " and the final '.'; the substituted parts are the two modelled member names (DistanceUnit, SpeedUnit) and the two enum values carried by the request.
  Affected (2 more): location-forecast-geofence-events-unit-system-mismatch#task#6, location-geofence-forecast-mismatched-units-rejected#task#4.

Cause 3 — location-forecast-geofence-events-unit-system-mismatch#task#7, expected status 200, actual 200:
  $.ForecastedEvents[0].NearestDistance: expected 0.249 (three decimals), got 0.2485484768949336 (unrounded double).
  $headers.content-type: expected 'application/json; charset=utf-8', got 'application/json' (the Cause 1 fault again).
  Affected (1 more): location-geofence-forecast-mismatched-units-rejected#task#3.

The quoted numeric value above is one recording's distance and is cited only to show the precision difference; the requirement is the resolution, not that number.

## Steps to Reproduce
1. Clone this checkout, boot the emulator, and replay the wire fixtures named under Traces (representative: location-forecast-geofence-events-unit-system-mismatch, step task#4; plus #task#5 and #task#7, and the fixtures location-forecast-geofence-events-unknown-collection and location-geofence-forecast-mismatched-units-rejected).
2. Cause 1: create a geofence collection, then POST /geofencing/v0/collections/<collection>/forecast-geofence-events with a valid DeviceState and matching units (e.g. DistanceUnit=Kilometers, SpeedUnit=KilometersPerHour). Inspect the response's Content-Type header: it must be 'application/json; charset=utf-8', not 'application/json'. The same holds for the 200 served when the request is otherwise valid.
3. Cause 2: call ForecastGeofenceEvents on an existing collection with mixed measurement systems, e.g. DistanceUnit=Kilometers with SpeedUnit=MilesPerHour (and the mirrored case DistanceUnit=Miles with SpeedUnit=KilometersPerHour). Expect 400 ValidationException whose message is "'DistanceUnit' must have value <the DistanceUnit implied by the request's SpeedUnit> when 'SpeedUnit' has value <the request's SpeedUnit>." and whose fieldList has no entry for this check; the emulator instead returns the 'must measure in the same measurement system' sentence plus a fieldList entry naming SpeedUnit.
4. Cause 3: call ForecastGeofenceEvents with a DeviceState positioned a short distance outside a geofence so a forecast is produced, and read ForecastedEvents[0].NearestDistance: it must be reported at the service's published resolution (three decimal places in the response DistanceUnit), not as a full-precision double.
