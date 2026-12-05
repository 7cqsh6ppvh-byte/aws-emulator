Issue-Source: trace-sweep-divergence
Issue-Trace: location-route-matrix-reports-unroutable-destination-per-cell
Issue-Step: task#2
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: location-route-matrix-reports-unroutable-destination-per-cell
Issue-Shape-Id: com.amazonaws.location#LocationService
Issue-Key: location|CalculateRouteMatrix|2xx->2xx|$.RouteMatrix[*][*].DurationSeconds
Issue-Commit: 400936b9180b7c3f6512a581e704766073f83e5f

# location CalculateRouteMatrix DurationSeconds is synthesized from straight-line math, not the calculator's road network

> _Note: this issue was identified against the code base at commit `400936b9180b7c3f6512a581e704766073f83e5f`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CalculateRouteMatrix

## Description
CalculateRouteMatrix (POST /routes/v0/calculators/{CalculatorName}/calculate/route-matrix) answers 200 with a correctly shaped matrix, but the travel time it reports in each routable cell is not a road-network duration: it is a closed-form function of the great-circle arc between the pair, so it diverges from the duration the route calculator's data provider actually produces. 1 cause.

Cause 1 of 1: RouteMatrix[i][j].DurationSeconds diverges from the data provider's road-network travel time for a routable departure/destination pair.
  AWS: Smithy: CalculateRouteMatrix output RouteMatrix -> RouteMatrixRow -> RouteMatrixEntry.DurationSeconds targets SensitiveDouble with @range(min: 0), documented as "The expected duration of travel for the route"; CalculateRouteMatrixSummary.DataSource names the provider (Esri | Grab | Here) whose "traffic and road network data" the routes are calculated from, and the operation doc states that a request without a departure time "uses the best time of day to travel with the best traffic conditions when calculating routes". The model fixes the member's type, sign and meaning but not the numeric result, so for the value itself this is recorded behavior only: the recording shows AWS answering this pair with DurationSeconds 506 (whole seconds, serialized without a fractional part) while the same pair's Distance was accepted, i.e. AWS's duration is NOT the pair's straight-line distance divided by a mode speed — it is the time over the provider's roads, which run longer and slower than any fixed multiple of the arc. The requirement is therefore that DurationSeconds be the travel time of a route over the calculator's road network for the requested TravelMode, consistent with the Distance reported in the same cell; 506 is this run's value for this run's coordinates and is not itself the requirement.
  Emulator: answers 200 and reports DurationSeconds 496.0 for the same cell (replay detail: "$.RouteMatrix[0][0].DurationSeconds: value_mismatch (expected 506, got 496.0)"). The value is computed analytically, with no road data involved: route_estimate takes the great-circle arc between the two positions, multiplies it by a fixed ROAD_CIRCUITY constant of 1.3 to stand in for road length, then splits that length between a fixed 5 km "access road" stretch at 50 km/h and the remainder at one top speed per travel mode (Car 60, Truck 45, Motorcycle 50, Bicycle 16, Walking 5 km/h), and rounds. Every routable cell of every matrix is therefore a deterministic function of the arc alone; departure time, traffic conditions, the calculator's stored DataSource and the actual road geometry change nothing. Secondary observation on the same value: the emulator renders the integral double as 496.0, where the recording carries 506 with no fractional part.
  Why: a client that reads DurationSeconds as an ETA gets a travel time that no road network produces and that is systematically off (short, here by ~2%) with an error that varies with the shape of the roads between each pair — so matrix-driven dispatch, time-window and arrival-estimate logic picks the wrong cell, and durations cannot be reconciled either with the Distance in the same cell or with the per-route duration the equivalent Routes API returns. Because the function is a fixed multiple of the arc, no departure time or traffic option a caller sets can be observed in the result at all.
  Fix: the operation's state/routing component — services/service-com-amazonaws-location-locationservice/src/state/routing.rs (route_estimate / road_seconds / ROAD_CIRCUITY / TRAVEL_MODE_SPEEDS_METRES_PER_SECOND), reached from services/service-com-amazonaws-location-locationservice/src/ops/calculate_route_matrix.rs. The duration a cell reports must come from the same road-network model the service measures the route's geometry with (and be consistent with the single-route path), not from an arc multiplied by a circuity constant; the serializer should also emit an integral duration the way AWS does.
  Traces: location-route-matrix-reports-unroutable-destination-per-cell#task#2.

Related open issues that do NOT cover this step (none carries this fixture's replay key, and none is on the location service's CalculateRouteMatrix): "geo-routes matrix and snap results are synthesized from straight-line math, not the road network" (20261204T120337Z-geo-routes-matrix-and-snap-results-are-synthesized.md) reports the same class of defect on the separate geo-routes service's V2 matrix surface, not on location; "Implement location CalculateRoute: unimplemented scaffold stub" (20261127T164020Z-location-calculateroute-stub.md) covers the single-route operation being unimplemented, not the matrix operation's duration synthesis.

## Evidence
Fixture location-route-matrix-reports-unroutable-destination-per-cell, step task#2 (CalculateRouteMatrix against a stored route calculator, with one unroutable destination so the matrix mixes error cells and measured cells), replayed against the emulator:

  expected: status 200; $.RouteMatrix[0][0].DurationSeconds = 506
  actual:   status 200; $.RouteMatrix[0][0].DurationSeconds = 496.0
  divergence_key: service=location|CalculateRouteMatrix|status=200->200|keys=$.RouteMatrix[0][0].DurationSeconds
  verdict: mismatch; affected_count 1 (this step only). The cell's Distance, the per-cell Error entries, Summary.RouteCount/ErrorCount/DataSource/DistanceUnit and the snapped position lists all matched — only the measured duration diverged.

Model evidence (services/service-com-amazonaws-location-locationservice/smithy-model/com-amazonaws-location-locationservice.json): RouteMatrixEntry.DurationSeconds = SensitiveDouble, @range(min: 0), doc "The expected duration of travel for the route."; RouteMatrixEntry.Distance = SensitiveDouble, @range(min: 0); CalculateRouteMatrixSummary.DataSource required, doc names Esri/Grab/Here as providers of "traffic and road network data used to calculate the routes".

Code evidence for the synthesis: services/service-com-amazonaws-location-locationservice/src/state/routing.rs lines 211 (ROAD_CIRCUITY = 1.3), 219 (STREET_SPEED_KILOMETRES_PER_HOUR = 50.0), 229 (ACCESS_ROAD_METRES = 5_000.0), 242-248 (road_seconds) and 268-279 (route_estimate: duration_seconds = road_seconds(great_circle_metres(from, to) * 1.3, travel_mode).round()), consumed per cell at services/service-com-amazonaws-location-locationservice/src/ops/calculate_route_matrix.rs lines 408-414. Inverting that formula for the recorded pair: 496 s implies a road length of ~7.27 km from the arc, where AWS's 506 s corresponds to ~7.43 km of road — the fixed 1.3 circuity is not the geometry of the roads between these two positions.

## Steps to Reproduce
1. Clone the repo and boot the emulator, then replay fixture location-route-matrix-reports-unroutable-destination-per-cell.
2. Create a route calculator resource, then POST /routes/v0/calculators/{CalculatorName}/calculate/route-matrix with DeparturePositions/DestinationPositions where at least one pair is routable (step task#2).
3. Read $.RouteMatrix[0][0].DurationSeconds. The emulator reports 496.0, computed as round(great_circle_metres * 1.3 split between 5 km at 50 km/h and the rest at the TravelMode top speed); AWS recorded 506 for the same request.
4. Confirm the value is arc-derived rather than road-derived: re-issue the same request with DepartNow / a future DepartureTime, or with a calculator created against a different DataSource — the emulator returns the identical DurationSeconds in every case.
5. Re-replay the fixture step after the fix; DurationSeconds must be the road-network travel time for the pair at the requested TravelMode, consistent with the cell's Distance, and serialized as an integral number of seconds.
