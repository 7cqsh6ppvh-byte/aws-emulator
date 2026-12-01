Issue-Source: trace-sweep-divergence
Issue-Trace: geo-routes-calculate-routes-truck-travel-mode-options-wiring-success
Issue-Step: task#1
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: geo-routes-calculate-routes-truck-travel-mode-options-wiring-success geo-routes-calculate-routes-zero-max-alternatives-returns-single-route
Issue-Shape-Id: com.amazonaws.georoutes#RoutesService
Issue-Key: geo-routes|CalculateRoutes|2xx->2xx|$.Routes[*].Legs[*].VehicleLegDetails.Arrival.Place.OriginalPosition[*]
Issue-Key: geo-routes|CalculateRoutes|2xx->2xx|$.Routes[*].Legs[*].VehicleLegDetails.Arrival.Place.Position[*]
Issue-Key: geo-routes|CalculateRoutes|2xx->2xx|$.Routes[*].Legs[*].VehicleLegDetails.Departure.Place.OriginalPosition[*]
Issue-Key: geo-routes|CalculateRoutes|2xx->2xx|$.Routes[*].Legs[*].VehicleLegDetails.Departure.Place.Position[*]
Issue-Commit: f1afbe5f314a7ecfb93125606febea6b43a04e1d

# CalculateRoutes leg Place positions are the request coordinates rounded and offset, not echoed and road-snapped

> _Note: this issue was identified against the code base at commit `f1afbe5f314a7ecfb93125606febea6b43a04e1d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CalculateRoutes

## Description
=== Cause 1 of 1: VehicleLegDetails Departure/Arrival Place.OriginalPosition loses the precision of the submitted coordinate and Place.Position is that rounded coordinate plus a fixed offset instead of the road-snapped point (fixtures geo-routes-calculate-routes-truck-travel-mode-options-wiring-success#task#1 and geo-routes-calculate-routes-zero-max-alternatives-returns-single-route#task#1) ===
AWS: Smithy com.amazonaws.georoutes#CalculateRoutes (POST /v2/routes, 200; output Routes @required RouteList, LegGeometryFormat @required, Notices @required, PricingBucket @required in header x-amz-geo-pricing-bucket). The leg's Departure/Arrival Place is com.amazonaws.georoutes#RouteVehiclePlace, whose two position members are distinct by design: OriginalPosition (Position23, @length min 2 max 3, sensitive) is documented 'Position provided in the request', and Position (@required, Position23, @length min 2 max 3, sensitive) is documented 'Position in World Geodetic System (WGS 84) format: [longitude, latitude]' — the point the service actually routes from/to after resolving the request coordinate onto the road network (RouteVehiclePlace also carries SideOfStreet and AccessPointDetails, which only make sense for a network-resolved point). The request's Origin and Destination are @required Position with @length min 2 max 2. So OriginalPosition must reproduce the submitted coordinate exactly, and Position must differ from it by the snap onto a routable segment. Recorded behavior only for the values: in the recording OriginalPosition carries the submitted coordinate at full precision (seven decimals, e.g. -122.3088001 / 47.4501999) and Position is displaced onto the road centreline in BOTH axes (e.g. -122.3029601 / 47.45124).
Emulator: both members are synthesized from a rounded copy of the request coordinate. OriginalPosition is the submitted value truncated: $.Routes[0].Legs[0].VehicleLegDetails.Arrival.Place.OriginalPosition[0] got -122.3088 where the recording has -122.3088001, [1] got 47.4502 where the recording has 47.4501999, and Departure.Place.OriginalPosition[0] got -122.341 where the recording has -122.3410001 — i.e. the echoed request position is rounded, which alone is a defect because this member is defined as the request's own value. Place.Position is then that rounded value shifted by a small fixed delta in longitude only, leaving latitude equal to the rounded original: Arrival.Place.Position got -122.308836 / 47.4502 where the recording has -122.3029601 / 47.45124, and Departure.Place.Position got -122.340836 / 47.6089 where the recording has -122.3409556 / 47.6089359. Status 200 and the response shape are correct; only these values diverge. Hypothesis: a shared position helper rounds the request coordinate to a fixed grid and adds a constant offset in place of resolving it against the routing graph.
Why: a client reads OriginalPosition to correlate a returned leg with the waypoint it submitted (often by exact comparison, or by index plus coordinate check) and Position to draw the departure/arrival marker and to anchor follow-up calls. Rounding OriginalPosition makes that correlation fail for coordinates that differ only below the grid step — two distinct submitted waypoints can come back identical — and a Position that is the input plus a constant longitude offset puts the marker off the road (mid-block or inside a building) while never changing latitude, so it disagrees with the leg geometry it is supposed to terminate, and SideOfStreet/AccessPointDetails derived from it are nonsense. Any assertion that OriginalPosition equals the submitted coordinate, or that Position lies on a routable segment, passes against AWS and fails here.
Fix: the CalculateRoutes handler in the geo-routes service crate and the shared position/snapping helper it uses when building RouteVehiclePlace — carry the submitted coordinate through to OriginalPosition verbatim at full double precision (no rounding, no grid quantization), and set Position from the actual resolution of that coordinate onto the nearest routable segment (displacing both longitude and latitude as the network requires) rather than from a constant offset.
Traces: geo-routes-calculate-routes-truck-travel-mode-options-wiring-success#task#1 (representative) and geo-routes-calculate-routes-zero-max-alternatives-returns-single-route#task#1 (affected_count 2).

Related open issue (it does NOT own this cluster — replay reports owned_by empty and stub_path empty): 20261129T220209Z-geo-routes-calculateisolines-snappedorigin-is-the-request-origin-quantized-not.md reports the same quantize-instead-of-snap fault for CalculateIsolines.SnappedOrigin; it covers a different operation and does not bind this step. The SnapToRoads bundle filed alongside this issue reports the same class of fault for the snap-to-roads result builder.

## Evidence
Replay of corpus simparity-wire-aws-v1 against the emulator built from this checkout: emulator_up true (health 200, data listener accepts), bootstrap_signal false, score_pct 46.7, 30 steps total / 14 passed / 16 mismatched, 10 divergence clusters. geo-routes is bootstrapped (service-com-amazonaws-georoutes-routesservice present in get_bootstrap_status().bootstrapped).

fixture geo-routes-calculate-routes-truck-travel-mode-options-wiring-success, step task#1 — verdict 'mismatch', service geo-routes, operation CalculateRoutes, expected_status 200, actual_status 200, affected_count 2 (also geo-routes-calculate-routes-zero-max-alternatives-returns-single-route#task#1), stub_path empty, owned_by empty.
divergence_key: service=geo-routes|CalculateRoutes|status=200->200|keys=$.Routes[0].Legs[0].VehicleLegDetails.Arrival.Place.OriginalPosition[0],$.Routes[0].Legs[0].VehicleLegDetails.Arrival.Place.OriginalPosition[1],$.Routes[0].Legs[0].VehicleLegDetails.Arrival.Place.Position[0],$.Routes[0].Legs[0].VehicleLegDetails.Arrival.Place.Position[1],$.Routes[0].Legs[0].VehicleLegDetails.Departure.Place.OriginalPosition[0],$.Routes[0].Legs[0].VehicleLegDetails.Departure.Place.Position[0],$.Routes[0].Legs[0].VehicleLegDetails.Departure.Place.Position[1]
  $.Routes[0].Legs[0].VehicleLegDetails.Arrival.Place.OriginalPosition[0]: value_mismatch (expected -122.3088001, got -122.3088)
  $.Routes[0].Legs[0].VehicleLegDetails.Arrival.Place.OriginalPosition[1]: value_mismatch (expected 47.4501999, got 47.4502)
  $.Routes[0].Legs[0].VehicleLegDetails.Arrival.Place.Position[0]: value_mismatch (expected -122.3029601, got -122.308836)
  $.Routes[0].Legs[0].VehicleLegDetails.Arrival.Place.Position[1]: value_mismatch (expected 47.45124, got 47.4502)
  $.Routes[0].Legs[0].VehicleLegDetails.Departure.Place.OriginalPosition[0]: value_mismatch (expected -122.3410001, got -122.341)
  $.Routes[0].Legs[0].VehicleLegDetails.Departure.Place.Position[0]: value_mismatch (expected -122.3409556, got -122.340836)
  $.Routes[0].Legs[0].VehicleLegDetails.Departure.Place.Position[1]: value_mismatch (expected 47.6089359, got 47.6089)

Reading (requirement vs recording values): the REQUIREMENT, per RouteVehiclePlace's member docs, is that OriginalPosition reproduces the coordinate submitted in the request exactly and that Position is that coordinate resolved onto the road network. Two value-independent facts show the emulator does neither: the emitted OriginalPosition is a rounded form of the submitted coordinate (it drops the sub-grid digits the recording preserves), and the emitted Position differs from it only in longitude by a constant small delta while latitude is left identical — a fixed offset, not a network snap (in the Arrival case the emitted latitude 47.4502 equals the emitted OriginalPosition latitude exactly). The specific Seattle-area coordinates above are this recording's values and are not part of the requirement.

## Steps to Reproduce
1. git_clone() the repo and let the emulator be built from that checkout.
2. replay_wire_corpus().
3. Replay fixture geo-routes-calculate-routes-truck-travel-mode-options-wiring-success, step task#1 — POST /v2/routes with an Origin and Destination given at full precision (more decimals than the emulator's grid step) and truck TravelMode options.
4. In the 200 response read Routes[0].Legs[0].VehicleLegDetails.Departure.Place and .Arrival.Place: OriginalPosition comes back as the submitted coordinate rounded, and Position as that rounded coordinate shifted only in longitude by a constant, with latitude equal to the rounded original.
5. Re-issue the call with the Origin moved by less than the emulator's grid step and observe OriginalPosition does not change — distinct submitted waypoints collapse to the same reported value.
6. Replay geo-routes-calculate-routes-zero-max-alternatives-returns-single-route, step task#1 for the same divergence on a single-route request.
7. The fix is confirmed when OriginalPosition equals the submitted coordinate exactly at full double precision, Place.Position is a road-snapped point displaced in both axes as the routing graph requires and consistent with the leg geometry it terminates, and geo-routes-calculate-routes-truck-travel-mode-options-wiring-success#task#1 replays clean.
