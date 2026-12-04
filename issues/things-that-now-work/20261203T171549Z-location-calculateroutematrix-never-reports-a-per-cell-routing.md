Issue-Source: trace-sweep-divergence
Issue-Trace: location-route-matrix-reports-unroutable-destination-per-cell
Issue-Step: task#2
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: location-route-matrix-reports-unroutable-destination-per-cell
Issue-Shape-Id: com.amazonaws.location#LocationService
Issue-Key: location|CalculateRouteMatrix|2xx->2xx|$.RouteMatrix[*][*].Distance
Issue-Key: location|CalculateRouteMatrix|2xx->2xx|$.RouteMatrix[*][*].DurationSeconds
Issue-Key: location|CalculateRouteMatrix|2xx->2xx|$.RouteMatrix[*][*].Error
Issue-Key: location|CalculateRouteMatrix|2xx->2xx|$.Summary.ErrorCount
Issue-Commit: dab7346ae0c9813afe7b827942aaa89c67016c71

# location CalculateRouteMatrix never reports a per-cell routing error, so an unroutable destination is answered with a fabricated route

> _Note: this issue was identified against the code base at commit `dab7346ae0c9813afe7b827942aaa89c67016c71`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CalculateRouteMatrix

## Description
Cause 1 of 2: CalculateRouteMatrix does not model per-cell routing failure. AWS: the response member RouteMatrix is a list of lists of RouteMatrixEntry, and RouteMatrixEntry is a union-in-practice of either a computed pair (Distance, DurationSeconds) OR an Error of shape RouteMatrixEntryError whose required member Code is one of the RouteMatrixErrorCode values RouteNotFound | RouteTooLong | PositionsNotFound | DestinationPositionNotFound | DeparturePositionNotFound | OtherValidationError (Smithy: CalculateRouteMatrix output RouteMatrix -> RouteMatrixEntry{Distance, DurationSeconds, Error}; RouteMatrixEntryError.Code @required -> RouteMatrixErrorCode; the shape's own documentation defines DestinationPositionNotFound as "The destination position was not found on the route network"). When a destination position cannot be snapped to the route network, AWS emits for that cell ONLY the Error member (Code=DestinationPositionNotFound, optional Message) and omits Distance and DurationSeconds, and it counts that cell in CalculateRouteMatrixSummary.ErrorCount, which the model documents as "The count of error results in the route matrix. If this number is 0, all routes were calculated successfully" (Summary.ErrorCount @required). The recorded response shows exactly that: RouteMatrix[0][1] = {"Code": "DestinationPositionNotFound"} under Error, no Distance/DurationSeconds, and Summary.ErrorCount = 1. Note the fixed/variable split: the error CODE is the fixed, required part driven by which position failed to snap; any Message text and the numeric Distance/DurationSeconds of the routable cells are values, never literals to copy. Emulator: the replay shows the emulator routes EVERY cell unconditionally — for the unroutable destination it emits $.RouteMatrix[0][1].Distance = 211.2685249915555 and $.RouteMatrix[0][1].DurationSeconds = 12676.111499493329 with $.RouteMatrix[0][1].Error missing (expected {'Code': 'DestinationPositionNotFound'}, got None), and reports $.Summary.ErrorCount = 0 where 1 was expected. Why: a client that inspects Summary.ErrorCount to decide whether the matrix is usable, or that branches on entry.Error before reading entry.Distance, concludes every origin/destination pair routed successfully. Against the emulator it silently consumes a fabricated distance and duration for a destination that is not on the route network at all, so unroutable-input handling (retry with a snapped position, surface the failure to the user, drop the cell) is never exercised and cannot be tested. Fix: the CalculateRouteMatrix handler in the location service crate — the per-cell route computation must classify a destination (or departure) position that cannot be snapped to the route network and populate that cell's RouteMatrixEntry.Error with the matching RouteMatrixErrorCode INSTEAD OF Distance/DurationSeconds, and the Summary builder must derive ErrorCount from the number of error cells rather than hardcoding 0.

Cause 2 of 2: the duration computed for the cells that DO route diverges from the recorded road-network value and is emitted at raw float precision. AWS: RouteMatrixEntry.DurationSeconds is a SensitiveDouble with @range min 0 and is produced by the configured data provider's road-network routing (Summary.DataSource is Esri | Grab | Here per CalculateRouteMatrixSummary.DataSource docs); recorded behavior only for the exact figure — the recording carries DurationSeconds 506 for the routable cell. Emulator: the same cell comes back as $.RouteMatrix[0][0].DurationSeconds = 335.743045845113 — both a different magnitude and a value carrying full binary-double precision rather than the provider-style rounded figure the recording shows. Hypothesis: the handler derives duration from a straight-line great-circle distance divided by a fixed speed constant rather than from a road-network cost, which both shortens the trip and leaks the unrounded quotient. Why: a client that renders or compares travel time, or asserts on the duration/distance relationship of a route, gets a value that is neither road-network-plausible nor shaped like AWS's, and golden-value tests over a route matrix cannot pass. The precision leak also matches the already-filed NearestDistance precision divergence in 20261129T075639Z-location-forecastgeofenceevents-responses-diverge-from-aws-content-type.md, which covers ForecastGeofenceEvents only and does NOT cover CalculateRouteMatrix. Fix: the CalculateRouteMatrix handler's route-cost computation and its response serializer in the location service crate — derive duration from the same route cost model the distance uses and round the emitted doubles the way the data provider does, rather than emitting the raw quotient. No other open issue names CalculateRouteMatrix (the nearest ones, 20261127T164020Z-location-calculateroute-stub.md and 20261203T131230Z-location-listroutecalculators-stub.md, are unimplemented-operation stubs for CalculateRoute and ListRouteCalculators).

Traces: both causes are observed in fixture location-route-matrix-reports-unroutable-destination-per-cell at step task#2 (single-member cluster, divergence_key service=location|CalculateRouteMatrix|status=200->200|keys=$.RouteMatrix[0][0].DurationSeconds,$.RouteMatrix[0][1].Distance,$.RouteMatrix[0][1].DurationSeconds,$.RouteMatrix[0][1].Error,$.Summary.ErrorCount).

## Evidence
Replay of fixture location-route-matrix-reports-unroutable-destination-per-cell, step task#2 (CalculateRouteMatrix, expected HTTP 200, actual HTTP 200 — body diverges):

Expected (recorded AWS response):
  $.RouteMatrix[0][0].DurationSeconds = 506
  $.RouteMatrix[0][1].Error = {"Code": "DestinationPositionNotFound"}
  $.RouteMatrix[0][1].Distance = (absent)
  $.RouteMatrix[0][1].DurationSeconds = (absent)
  $.Summary.ErrorCount = 1

Actual (emulator):
  $.RouteMatrix[0][0].DurationSeconds = 335.743045845113   (value_mismatch)
  $.RouteMatrix[0][1].Error = None                          (missing)
  $.RouteMatrix[0][1].Distance = 211.2685249915555          (unexpected_present)
  $.RouteMatrix[0][1].DurationSeconds = 12676.111499493329  (unexpected_present)
  $.Summary.ErrorCount = 0                                  (value_mismatch)

Model evidence (Smithy, com-amazonaws-location-locationservice): CalculateRouteMatrix output = {RouteMatrix @required, SnappedDeparturePositions, SnappedDestinationPositions, Summary @required}; RouteMatrixEntry = {Distance: SensitiveDouble @range(min 0), DurationSeconds: SensitiveDouble @range(min 0), Error: RouteMatrixEntryError}; RouteMatrixEntryError = {Code @required -> RouteMatrixErrorCode, Message}; RouteMatrixErrorCode values = RouteNotFound, RouteTooLong, PositionsNotFound, DestinationPositionNotFound, DeparturePositionNotFound, OtherValidationError; CalculateRouteMatrixSummary.ErrorCount @required, documented as "The count of error results in the route matrix. If this number is 0, all routes were calculated successfully."

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the wire corpus (trace set simparity-wire-aws-v1).
2. Replay fixture location-route-matrix-reports-unroutable-destination-per-cell, step task#2: POST /routes/v0/calculators/{CalculatorName}/calculate/route-matrix with one DeparturePosition and two DestinationPositions, where the second destination position is not on the route network.
3. Inspect the 200 response body: RouteMatrix[0][1] carries Distance and DurationSeconds and no Error, and Summary.ErrorCount is 0.
4. Expected (AWS, per the recording): RouteMatrix[0][1] carries only Error = {Code: "DestinationPositionNotFound"} with Distance/DurationSeconds absent, and Summary.ErrorCount is 1.
5. Also compare RouteMatrix[0][0].DurationSeconds: the emulator answers an unrounded 335.743045845113 where the recorded road-network duration is 506.
