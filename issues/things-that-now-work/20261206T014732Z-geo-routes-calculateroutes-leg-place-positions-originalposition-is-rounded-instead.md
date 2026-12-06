Issue-Source: trace-sweep-divergence
Issue-Trace: geo-routes-calculate-routes-truck-travel-mode-options-wiring-success
Issue-Step: task#1
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: geo-routes-calculate-routes-truck-travel-mode-options-wiring-success geo-routes-calculate-routes-zero-max-alternatives-returns-single-route
Issue-Shape-Id: com.amazonaws.georoutes#RoutesService
Issue-Key: geo-routes|CalculateRoutes|2xx->2xx|$.Routes[*].Legs[*].VehicleLegDetails.Arrival.Place.OriginalPosition[*]
Issue-Key: geo-routes|CalculateRoutes|2xx->2xx|$.Routes[*].Legs[*].VehicleLegDetails.Arrival.Place.Position[*]
Issue-Key: geo-routes|CalculateRoutes|2xx->2xx|$.Routes[*].Legs[*].VehicleLegDetails.Departure.Place.OriginalPosition[*]
Issue-Key: geo-routes|CalculateRoutes|2xx->2xx|$.Routes[*].Legs[*].VehicleLegDetails.Departure.Place.Position[*]
Issue-Commit: bab850f82df7fff410692c4eec7941c9dc9e950b

# CalculateRoutes leg Place positions: OriginalPosition is rounded instead of echoed and Position is a small offset instead of the road-snapped access point

> _Note: this issue was identified against the code base at commit `bab850f82df7fff410692c4eec7941c9dc9e950b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CalculateRoutes

## Description
This issue carries ONE cause (Cause 1 of 1), reported by replay as a single cluster covering two CalculateRoutes fixtures. It is net-new: replay reports stub_path empty and owned_by empty for it, and every previously filed CalculateRoutes issue is in the RESOLVED folder (20261201T225742Z-geo-routes-calculateroutes-leg-place-positions-are-the-request-coordinates.md, 20261126T142543Z-geo-routes-calculateroutes-and-snaptoroads-positions-snapped-geometry-and-match.md, 20261029T172141Z-geo-routes-success-response-synthesis-diverges-across-calculateroutes-optimizewaypoints-and.md), so none of them covers this failure. The still-open geo-routes issues 20261205T193401Z-geo-routes-5-causes-route-matrix-metrics-waypoint.md and 20261204T022759Z-geo-routes-calculateisolines-snappedorigin-is-a-synthesized-perturbation-of-the.md report the same family of fault for CalculateRouteMatrix/OptimizeWaypoints/SnapToRoads and for CalculateIsolines.SnappedOrigin, but they bind different operations and different steps and do NOT own this cluster.

=== Cause 1 of 1: the Place of a vehicle leg's Departure/Arrival carries a rounded copy of the request coordinate in OriginalPosition and a locally perturbed copy of it in Position, instead of the verbatim request coordinate and the road-network access point (fixture geo-routes-calculate-routes-truck-travel-mode-options-wiring-success, step task#1) ===

AWS: Smithy com.amazonaws.georoutes#CalculateRoutes (POST /v2/routes, 200; input Origin @required Position @length 2 and Destination @required Position @length 2, both @sensitive; output Routes @required RouteList, LegGeometryFormat @required, Notices @required, PricingBucket @required in header x-amz-geo-pricing-bucket; errors ValidationException 400, AccessDeniedException 403, ThrottlingException 429, InternalServerException 500). Each vehicle leg's RouteVehicleLegDetails has Departure @required (RouteVehicleDeparture) and Arrival @required (RouteVehicleArrival), each with Place @required of shape com.amazonaws.georoutes#RouteVehiclePlace. That shape distinguishes TWO coordinate members with different contracts:
  * OriginalPosition (Position23, @length 2..3, @sensitive) is documented exactly as "Position provided in the request." It is an ECHO member: its value is the coordinate the caller submitted, reproduced at the precision the caller submitted it. Nothing in the model permits re-quantizing it.
  * Position (Position23, @required, @length 2..3, @sensitive) is documented "Position in World Geodetic System (WGS 84) format: [longitude, latitude]" on a shape whose own doc is "Place details corresponding to the arrival or departure" and which also carries SideOfStreet (RouteSideOfStreet) and AccessPointDetails (RouteAccessPointDetails). Those siblings establish what Position is: the point on the routable network where the leg actually departs from or arrives at - the access point reached by the routed path, on a specific side of a specific street - which is why it can be an appreciable distance from the submitted coordinate and why it is the member a client renders or hands to a driver.
The requirement is therefore structural and value-independent: OriginalPosition == the request coordinate verbatim, and Position == a point on the road network produced by snapping/access-point selection, derived from the same routed path the rest of the leg is derived from. Recorded behavior only for the magnitudes: in the recording OriginalPosition reproduces the submitted coordinates to all of their significant digits (seven decimal places), while Position differs from OriginalPosition by a route-dependent amount - for the arrival Place by roughly 4e-3 degrees of longitude and 1e-3 of latitude (several hundred metres, the distance to the access point on the road the route actually uses) and for the departure Place by a much smaller amount, i.e. the offset is not a constant.

Emulator: status 200 is correct and the response shape validates (all @required members present, both Place members emitted), but both coordinate contracts are broken in the same Place objects:
  * OriginalPosition is QUANTIZED rather than echoed. The arrival Place came back with OriginalPosition[0] -122.3088 where the request/recording has -122.3088001, and OriginalPosition[1] 47.4502 where the recording has 47.4501999; the departure Place came back with OriginalPosition[0] -122.341 where the recording has -122.3410001. In every instance the emitted value is the request coordinate rounded to a shorter decimal form, so the digits the caller sent are discarded. This is diagnostic on its own: an echo member cannot lose precision, whatever the routing model does.
  * Position is a small perturbation of that rounded OriginalPosition rather than a snapped access point. The arrival Place came back with Position (-122.3088401, 47.4501978) against the recording's (-122.3029601, 47.45124) - the emulator's value sits ~4e-5 degrees from its own OriginalPosition while the recording's sits ~6e-3 degrees away, on the road the route uses. The departure Place came back with Position (-122.3408354, 47.6089085) against the recording's (-122.3409556, 47.6089359). Hypothesis: Position is computed as OriginalPosition plus a small synthesized offset (the same local-jitter helper that the open CalculateRouteMatrix/SnapToRoads and CalculateIsolines issues describe), so it is never put onto a segment and is not consistent with the leg's own geometry.

Why: a client that trusts AWS's contract gets two different things wrong. First, OriginalPosition is what a caller correlates its own input against (matching a response leg back to the waypoint record it submitted, or round-tripping a stored coordinate); a rounded echo breaks exact comparison and silently relocates the stored point, and no error is raised because the response is well-formed. Second, Position is what the caller renders as the pickup/drop-off pin, hands to a driver, or compares against the leg geometry's endpoints; a point that is merely near the submitted coordinate instead of on the routable network puts the pin off-road, loses the side-of-street/access-point semantics that SideOfStreet and AccessPointDetails are there to express, and makes the Place inconsistent with the leg's own polyline. Any assertion that OriginalPosition equals the submitted coordinate exactly, that Position differs from OriginalPosition by the distance to the road, or that Position lies on the leg geometry, passes against AWS and fails here.

Fix: the CalculateRoutes handler in the geo-routes service crate and the shared place/snapping helper it calls when it builds RouteVehicleLegDetails.Departure.Place and .Arrival.Place - carry the request coordinate through to OriginalPosition unmodified (no rounding or re-formatting of the parsed value), and compute Position by selecting the access point on the routed network for that place (same routing/snapping model used for the leg geometry and for SideOfStreet/AccessPointDetails) instead of adding a synthesized offset to the original coordinate.

Traces: geo-routes-calculate-routes-truck-travel-mode-options-wiring-success#task#1 (cluster representative) and geo-routes-calculate-routes-zero-max-alternatives-returns-single-route#task#1 (affected_count 2) - the second fixture exercises the same Places through a MaxAlternatives=0 single-route request, so a fix verified only on the truck fixture leaves it unreplayed.

Note on values: the Seattle-area coordinates quoted above are this recording's values and are NOT part of the requirement; the requirements are the two contracts stated under AWS (verbatim echo; snapped access point).

## Evidence
Replay of corpus simparity-wire-aws-v1 against the emulator built from this checkout: emulator_up true (/__admin/health answered 200 and the data listener accepts), bootstrap_signal false, score_pct 56.7, fixtures_replayed 17, steps_total 30 / passed 17 / mismatched 13 / errored 0 / blocked 0, steps_diverged 10, not_implemented 3, divergence_count 7. geo-routes is bootstrapped (service-com-amazonaws-georoutes-routesservice is present in get_bootstrap_status().bootstrapped and pending is empty). Of the seven clusters, six carry owned_by (CalculateIsolines, CalculateRouteMatrix, OptimizeWaypoints x2, SnapToRoads x2); none carries stub_path; this CalculateRoutes cluster is the only one with owned_by empty.

Cluster: service geo-routes, operation CalculateRoutes, verdict 'mismatch', expected_status 200, actual_status 200, affected_count 2, stub_path empty, owned_by empty.
fixture_id geo-routes-calculate-routes-truck-travel-mode-options-wiring-success, step_key task#1 (representative); also affected geo-routes-calculate-routes-zero-max-alternatives-returns-single-route#task#1.
divergence_key: service=geo-routes|CalculateRoutes|status=200->200|keys=$.Routes[0].Legs[0].VehicleLegDetails.Arrival.Place.OriginalPosition[0],$.Routes[0].Legs[0].VehicleLegDetails.Arrival.Place.OriginalPosition[1],$.Routes[0].Legs[0].VehicleLegDetails.Arrival.Place.Position[0],$.Routes[0].Legs[0].VehicleLegDetails.Arrival.Place.Position[1],$.Routes[0].Legs[0].VehicleLegDetails.Departure.Place.OriginalPosition[0],$.Routes[0].Legs[0].VehicleLegDetails.Departure.Place.Position[0],$.Routes[0].Legs[0].VehicleLegDetails.Departure.Place.Position[1]

Expected vs actual (expected = recorded AWS response, actual = emulator):
  $.Routes[0].Legs[0].VehicleLegDetails.Arrival.Place.OriginalPosition[0]: expected -122.3088001, got -122.3088   (echo member lost 3 significant digits)
  $.Routes[0].Legs[0].VehicleLegDetails.Arrival.Place.OriginalPosition[1]: expected 47.4501999, got 47.4502       (echo member rounded up)
  $.Routes[0].Legs[0].VehicleLegDetails.Arrival.Place.Position[0]: expected -122.3029601, got -122.3088401
  $.Routes[0].Legs[0].VehicleLegDetails.Arrival.Place.Position[1]: expected 47.45124, got 47.4501978
  $.Routes[0].Legs[0].VehicleLegDetails.Departure.Place.OriginalPosition[0]: expected -122.3410001, got -122.341  (echo member truncated)
  $.Routes[0].Legs[0].VehicleLegDetails.Departure.Place.Position[0]: expected -122.3409556, got -122.3408354
  $.Routes[0].Legs[0].VehicleLegDetails.Departure.Place.Position[1]: expected 47.6089359, got 47.6089085

Model evidence (Smithy, services/service-com-amazonaws-georoutes-routesservice/smithy-model/com-amazonaws-georoutes-routesservice.json): CalculateRoutes POST /v2/routes, 200; Origin/Destination @required Position @length 2. com.amazonaws.georoutes#RouteVehiclePlace.OriginalPosition (Position23, @length 2..3, @sensitive) doc "Position provided in the request."; .Position (Position23, @required, @length 2..3, @sensitive) doc "Position in World Geodetic System (WGS 84) format: [longitude, latitude]."; siblings SideOfStreet (RouteSideOfStreet) and AccessPointDetails (RouteAccessPointDetails); shape doc "Place details corresponding to the arrival or departure." com.amazonaws.georoutes#RouteVehicleLegDetails.Arrival/@required and .Departure/@required; com.amazonaws.georoutes#RouteVehicleArrival.Place @required.

Two facts independent of the recording's particular numbers: (1) the emulator's OriginalPosition values are strictly shorter decimal forms of the recorded ones in all three affected coordinates, which an echo member cannot produce; (2) the emulator's Position sits ~4e-5 degrees from its own OriginalPosition while the recorded Position sits ~6e-3 degrees away for the arrival and ~1.5e-4 away for the departure - a route-dependent distance, not a constant - so the emulator is offsetting the input rather than snapping to the network. No status, error code or error message diverges in this cluster: both expected and actual are 200.

## Steps to Reproduce
1. git_clone() the repo and let the emulator be built from that checkout.
2. replay_wire_corpus() - 7 divergence clusters, all service geo-routes; this CalculateRoutes cluster is the only one with stub_path empty AND owned_by empty.
3. Replay geo-routes-calculate-routes-truck-travel-mode-options-wiring-success#task#1: POST /v2/routes with an Origin and Destination whose coordinates carry seven decimal places and TravelMode/TravelModeOptions set for a truck.
4. In the 200 response, compare $.Routes[0].Legs[0].VehicleLegDetails.Departure.Place.OriginalPosition and .Arrival.Place.OriginalPosition against the coordinates in the REQUEST body: they are not equal - the emitted values are the request values rounded to a shorter decimal form (e.g. the 7-decimal arrival longitude comes back with 4 decimals). An echo member must be byte-for-byte the submitted value.
5. In the same response, compare each Place's Position against its own OriginalPosition and against the leg's geometry: Position differs from OriginalPosition only by a small fixed-magnitude offset and does not lie on the leg's road geometry, where AWS returns the access point on the routed road (hundreds of metres away for the arrival in this fixture) consistent with SideOfStreet/AccessPointDetails.
6. Replay geo-routes-calculate-routes-zero-max-alternatives-returns-single-route#task#1 (same cluster, MaxAlternatives=0) and observe the identical Place behaviour, confirming it is the shared place-building helper and not one fixture's response path.
7. The fix is confirmed when: OriginalPosition reproduces the submitted coordinate exactly for both Departure and Arrival Places; Position is the routed-network access point for that place (consistent with the leg geometry and with SideOfStreet/AccessPointDetails) rather than OriginalPosition plus an offset; and both fixtures above replay clean.

## Resolution: cause 1 DECLINED — both contracts are already implemented; the two residual values are not derivable from a rule

Closed with no behaviour change, with both RULES the report derives now spanned by a test. The
report's hypotheses are pinned false: nothing quantizes the echo and nothing offsets the match.

* `OriginalPosition` is the coordinate the request supplied, carried out untouched:
  `services/service-com-amazonaws-georoutes-routesservice/src/ops/calculate_routes.rs:733`
  (`SequencePoint::submitted_position` → `state::echoed_position`, which applies nothing to the
  parsed double), used by both `vehicle_place` and `pedestrian_place`. The same helper carries the
  echo in `src/ops/snap_to_roads.rs` and `src/ops/optimize_waypoints.rs`, so the rule holds in one
  place for the crate.
* `Position` is the point of the road network travel departs from or arrives at:
  `SequencePoint::reported_position` reports `ComAmazonawsGeoroutesRoutesserviceState::snap`'s
  projection onto the nearest carriageway (`src/state.rs`), which is the very `SnappedPosition`
  the leg's geometry begins and ends at (`leg_between` / `PathVertex::endpoint`) and that the
  leg's distance, duration, travel steps and major-road labels are traversed from. It moves both
  coordinates and by a distance read off the roads near the submitted coordinate.

Both are now asserted end-to-end through the service's own codec, over a class of inputs rather
than one row, by
`services/service-com-amazonaws-georoutes-routesservice/tests/all/response_detail.rs`
(`a_leg_place_echoes_the_request_and_terminates_the_leg_geometry`, nine rows): the echo equals the
submitted double by `f64::to_bits`, `Position` lies on a carriageway and equals the leg geometry's
terminus, and across the rows the echo-to-match distance takes several distinct values spread over
metres — which a constant offset added to the echo cannot produce.

What remains divergent in the recording, and why it is declined rather than fitted:

* the recorded `OriginalPosition` is the submitted coordinate moved by ONE unit of the seventh
  decimal of a degree (~1 cm) on three of its four coordinates and unmoved on the fourth — so the
  recording itself is not the verbatim echo the member's own documentation describes, but that
  coordinate as AWS's internal fixed-point representation rounds it, below the precision the API
  publishes. No documented rule and nothing in the model states that rounding; reproducing it
  would mean re-deriving AWS's float-to-fixed-point conversion from this one recording's four
  numbers.
* the recorded `Position` is the access point on AWS's real road graph (~500 m from the submitted
  coordinate for the arrival place of this fixture, ~1e-4 degrees for the departure). The
  emulator's is the access point on its own network, which carries a road every ~55 m of mapped
  territory. The recorded coordinate is a property of AWS's road data, not of a rule, so it cannot
  be computed here.

Replay therefore still reports these four keys as diverging; both are value-only differences on a
200 that agrees in status, shape and every other member.
