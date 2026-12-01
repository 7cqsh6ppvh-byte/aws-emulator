Issue-Source: trace-sweep-divergence
Issue-Trace: geo-routes-optimize-waypoints-basic-success
Issue-Step: task#1
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: geo-routes-optimize-waypoints-basic-success geo-routes-optimize-waypoints-duplicate-ids-rejected geo-routes-optimize-waypoints-appointment-without-service-duration-rejected geo-routes-optimize-waypoints-origin-only-rejected
Issue-Shape-Id: com.amazonaws.georoutes#RoutesService
Issue-Key: geo-routes|OptimizeWaypoints|2xx->2xx|$.Connections[*].Distance
Issue-Key: geo-routes|OptimizeWaypoints|2xx->2xx|$.Connections[*].From
Issue-Key: geo-routes|OptimizeWaypoints|2xx->2xx|$.Connections[*].To
Issue-Key: geo-routes|OptimizeWaypoints|2xx->2xx|$.Connections[*].TravelDuration
Issue-Key: geo-routes|OptimizeWaypoints|2xx->2xx|$.Distance
Issue-Key: geo-routes|OptimizeWaypoints|2xx->2xx|$.Duration
Issue-Key: geo-routes|OptimizeWaypoints|2xx->2xx|$.TimeBreakdown.TravelDuration
Issue-Related: 20261127T092654Z-geo-routes-optimizewaypoints-diverges-on-appointment-validation-impeding-waypoint-reporting.md
Issue-Commit: ddbf8eedb55b141b4bb10666e68faea29f8a5fde

# OptimizeWaypoints returns an unoptimized visiting sequence and straight-line tour metrics

> _Note: this issue was identified against the code base at commit `ddbf8eedb55b141b4bb10666e68faea29f8a5fde`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
OptimizeWaypoints

## Description
geo-routes answers OptimizeWaypoints (POST /v2/optimize-waypoints) with HTTP 200 and a structurally complete body, but the two things the operation exists to compute are still synthesized rather than routed: the ORDER in which the waypoints are visited is not the optimized sequence AWS returns, and the per-connection Distance/TravelDuration (and therefore every aggregate derived from them) are geometric estimates rather than road-network values. One step additionally reports a lower pricing tier than AWS. This bundle carries THREE causes, one per replay divergence cluster.

=== Cause 1 of 3: the returned visiting sequence is not the optimized sequence, and the per-leg/total metrics diverge ===
AWS: Smithy com.amazonaws.georoutes#OptimizeWaypoints returns OptimizeWaypointsResponse with @required Connections (WaypointOptimizationConnectionList), @required Distance (DistanceMeters, long, range 0..4294967295), @required Duration (DurationSeconds) and @required TimeBreakdown (WaypointOptimizationTimeBreakdown with @required TravelDuration/WaitDuration/RestDuration/ServiceDuration). WaypointOptimizationConnection has @required From and @required To (WaypointId, @length 1..100, @pattern ^[^,;!]+$) documented as "contains the ID of the starting waypoint in this connection" / "Contains the ID of the ending waypoint in this connection", plus @required Distance ("Distance of the step") and @required TravelDuration (seconds). Input OptimizeSequencingFor is WaypointOptimizationSequencingObjective = FastestRoute|ShortestRoute, i.e. the service re-orders the requested waypoints to minimize that objective; the Connections list chains Origin -> ... -> Destination in that optimized order and the top-level Distance/Duration and TimeBreakdown.TravelDuration are the sums over that chain. The per-leg metres and seconds are road-network values for the actual drivable path between consecutive stops (recorded behavior only for the concrete numbers; the model states the members, not the road graph).
Emulator: the chain is emitted in the order the waypoints were submitted rather than the optimized order, and the metrics are straight-line-derived. In the representative step the recorded chain visits pioneer-square before space-needle and the emulator visits space-needle first ($.Connections[0].To 'pioneer-square' -> 'space-needle', $.Connections[1].From 'pioneer-square' -> 'space-needle', $.Connections[1].To 'space-needle' -> 'pioneer-square'), and in the same response every leg metric and every total is wrong ($.Connections[0].Distance, $.Connections[0].TravelDuration, $.Connections[1].Distance, $.Connections[1].TravelDuration, $.Distance, $.Duration, $.TimeBreakdown.TravelDuration all value_mismatch). Status is 200 on both sides, so this is purely a body divergence; the recorded values quoted under Evidence are that recording's values, the requirement is that the sequence be the optimized one and the metrics be the routed ones.
Why: the whole point of the call is the order. A dispatcher that feeds OptimizedWaypoints/Connections to a driver sends them to the wrong stop first and quotes a tour length and ETA that do not match what AWS computed, so delivery windows, driver-hours checks and cost estimates built on Distance/Duration are all wrong, and the emulator cannot be used to test any code that compares tours or asserts the optimization objective had an effect.
Fix: the OptimizeWaypoints handler in the geo-routes service crate - sequence the requested waypoints against the routing graph under the request's OptimizeSequencingFor objective instead of preserving request order, and take each connection's Distance/TravelDuration from the routed leg, with the top-level Distance/Duration and TimeBreakdown accumulated from those legs.
Traces: geo-routes-optimize-waypoints-basic-success#task#1 (representative) and geo-routes-optimize-waypoints-duplicate-ids-rejected#task#2 (same cluster, affected_count 2).

=== Cause 2 of 3: with generated waypoint ids the sequence is still not optimized, and the pricing bucket for the same request is understated ===
AWS: WaypointOptimizationWaypoint.Id is optional while WaypointOptimizationOptimizedWaypoint.Id and Connection.From/.To are @required, so the service synthesizes ids of the form "Waypoint" + the waypoint's zero-based request index and then reports the chain in the OPTIMIZED order over those ids (recorded behavior only for the id form). The recording's chain is Origin -> Waypoint1 -> Waypoint0 -> Waypoint2 -> Destination, i.e. the optimized order is a permutation of the request order. OptimizeWaypointsResponse.PricingBucket is @required (plain String) and bound to the response header x-amz-geo-pricing-bucket; for a request carrying the appointment/constraint feature set the recorded tier is "Premium" (recorded behavior only - the member is unenumerated, so the tier names and the request-feature-to-tier rule come from the recording).
Emulator: the id FORM now matches, but the sequence does not - the emulator chains Waypoint0 -> Waypoint2 -> Waypoint1 where the recording chains Waypoint1 -> Waypoint0 -> Waypoint2 ($.Connections[0].To, $.Connections[1].From/.To, $.Connections[2].From/.To, $.Connections[3].From all value_mismatch), and the same response reports $headers.x-amz-geo-pricing-bucket 'Advanced' where the recording has 'Premium'. Status 200 on both sides.
Why: a caller that omitted waypoint ids has only the generated ids to correlate the plan back to its input, and it receives a differently ordered tour than AWS would give for the identical request - so the same request produces a different driving plan against the emulator than against AWS. The understated pricing tier makes cost-attribution and budget-guard code read a premium call as a cheaper one, so spend reports and tier gates that should trip do not.
Fix: the OptimizeWaypoints handler (sequencing, as in Cause 1 - the generated-id path must use the same optimized ordering) and its response serializer in the geo-routes service crate, which must derive PricingBucket from the request's feature set rather than emitting a constant tier. Note the open issue 20261127T092654Z-geo-routes-optimizewaypoints-diverges-on-appointment-validation-impeding-waypoint-reporting.md describes the same pricing-bucket understatement and the same generated-id area, but replay reports owned_by EMPTY for this cluster - its Issue-Trace-Ids name the fixture without a step, so its pointer resolves only to that fixture's task#2 cluster and this task#1 cluster is unowned.
Traces: geo-routes-optimize-waypoints-appointment-without-service-duration-rejected#task#1 (affected_count 1).

=== Cause 3 of 3: even a single-leg tour, where no re-ordering is possible, returns synthesized distance and duration ===
AWS: with one intermediate stop the sequence is forced, so the only thing left to compute is the leg itself - Connections[0].Distance / Connections[0].TravelDuration, and the @required top-level Distance/Duration and TimeBreakdown.TravelDuration that equal them for a single-leg tour. Those are the road-network metres and seconds for the drivable path (recorded behavior only for the concrete values).
Emulator: the single leg's metres and seconds both diverge and carry straight through into the aggregates ($.Connections[0].Distance, $.Connections[0].TravelDuration, $.Distance, $.Duration, $.TimeBreakdown.TravelDuration all value_mismatch; the emulator's distance is longer and its duration shorter than the recording's). Status 200 on both sides. This cluster isolates the metric defect from the sequencing defect: no ordering choice exists here, yet the numbers are still wrong, so the two halves of Cause 1 are independent and must both be fixed.
Why: any client that sums tour distance for mileage reimbursement, fuel or driver-hours, or that compares a tour against a threshold, gets a different answer from the emulator than from AWS for the simplest possible tour - and because the aggregates are derived from the same synthesized leg, the error is self-consistent and invisible to a client sanity-check.
Fix: the OptimizeWaypoints leg-metric computation in the geo-routes service crate - route each connection over the road graph and derive Distance/TravelDuration from it, instead of estimating from the straight-line distance between the two positions.
Traces: geo-routes-optimize-waypoints-origin-only-rejected#task#2 (affected_count 1).

Other open geo-routes issues (20261127T083515Z road snapping, 20261129T025033Z CalculateRouteMatrix, 20261129T220209Z CalculateIsolines) cover other operations and own other clusters; replay reports owned_by empty for all three clusters above. The resolved issues 20261125T151644Z-geo-routes-optimizewaypoints-returns-the-requested-waypoint-order-rather-than.md, 20261116T014451Z-geo-routes-optimizewaypoints-per-connection-distance-and-travelduration-are-straight.md and 20261129T220209Z-geo-routes-optimizewaypoints-sequence-generated-waypoint-ids-and-tour-metrics.md are CLOSED and therefore cover nothing here - the sequencing and metric divergences they describe are still reproducible on this checkout.

## Evidence
Replay of corpus simparity-wire-aws-v1 against the emulator built from this checkout: emulator_up true, bootstrap_signal false, 30 steps total, 10 passed, 20 mismatched, 14 divergence clusters. All three causes are verdict "mismatch", service geo-routes, operation OptimizeWaypoints, stub_path empty, owned_by empty.

Cause 1 - fixture geo-routes-optimize-waypoints-basic-success, step task#1 (expected_status 200, actual_status 200), affected_count 2 (also geo-routes-optimize-waypoints-duplicate-ids-rejected#task#2):
  $.Connections[0].Distance: value_mismatch (expected 1631, got 1754)
  $.Connections[0].To: value_mismatch (expected 'pioneer-square', got 'space-needle')
  $.Connections[0].TravelDuration: value_mismatch (expected 312, got 316)
  $.Connections[1].Distance: value_mismatch (expected 3144, got 3718)
  $.Connections[1].From: value_mismatch (expected 'pioneer-square', got 'space-needle')
  $.Connections[1].To: value_mismatch (expected 'space-needle', got 'pioneer-square')
  $.Connections[1].TravelDuration: value_mismatch (expected 508, got 670)
  $.Distance: value_mismatch (expected 4775, got 5472)
  $.Duration: value_mismatch (expected 820, got 986)
  $.TimeBreakdown.TravelDuration: value_mismatch (expected 820, got 986)
divergence_key: service=geo-routes|OptimizeWaypoints|status=200->200|keys=$.Connections[0].Distance,$.Connections[0].To,$.Connections[0].TravelDuration,$.Connections[1].Distance,$.Connections[1].From,$.Connections[1].To,$.Connections[1].TravelDuration,$.Distance,$.Duration,$.TimeBreakdown.TravelDuration
Requirement: the chain order (pioneer-square visited before space-needle in this recording) is the optimized permutation of the requested waypoints, and each leg's Distance/TravelDuration plus the summed Distance/Duration/TimeBreakdown.TravelDuration are routed values. The waypoint ids, metres and seconds above are this recording's values, not the requirement.

Cause 2 - fixture geo-routes-optimize-waypoints-appointment-without-service-duration-rejected, step task#1 (200 -> 200), affected_count 1:
  $.Connections[0].To: value_mismatch (expected 'Waypoint1', got 'Waypoint0')
  $.Connections[1].From: value_mismatch (expected 'Waypoint1', got 'Waypoint0')
  $.Connections[1].To: value_mismatch (expected 'Waypoint0', got 'Waypoint2')
  $.Connections[2].From: value_mismatch (expected 'Waypoint0', got 'Waypoint2')
  $.Connections[2].To: value_mismatch (expected 'Waypoint2', got 'Waypoint1')
  $.Connections[3].From: value_mismatch (expected 'Waypoint2', got 'Waypoint1')
  $headers.x-amz-geo-pricing-bucket: value_mismatch (expected 'Premium', got 'Advanced')
divergence_key: service=geo-routes|OptimizeWaypoints|status=200->200|keys=$.Connections[0].To,$.Connections[1].From,$.Connections[1].To,$.Connections[2].From,$.Connections[2].To,$.Connections[3].From,$headers.x-amz-geo-pricing-bucket
Requirement: the generated ids are "Waypoint" + request index (already matching) AND the chain order is the optimized one (Origin -> Waypoint1 -> Waypoint0 -> Waypoint2 -> Destination in this recording); x-amz-geo-pricing-bucket carries the tier the request's feature set bills at ('Premium' here).

Cause 3 - fixture geo-routes-optimize-waypoints-origin-only-rejected, step task#2 (200 -> 200), affected_count 1:
  $.Connections[0].Distance: value_mismatch (expected 1227, got 1327)
  $.Connections[0].TravelDuration: value_mismatch (expected 241, got 239)
  $.Distance: value_mismatch (expected 1227, got 1327)
  $.Duration: value_mismatch (expected 241, got 239)
  $.TimeBreakdown.TravelDuration: value_mismatch (expected 241, got 239)
divergence_key: service=geo-routes|OptimizeWaypoints|status=200->200|keys=$.Connections[0].Distance,$.Connections[0].TravelDuration,$.Distance,$.Duration,$.TimeBreakdown.TravelDuration
Requirement: for a single-leg tour the leg's routed Distance/TravelDuration are reported and the top-level Distance/Duration/TimeBreakdown.TravelDuration equal them. The metres/seconds are this recording's values.

No status, error code or error message diverges in any of the three clusters: all are 200 -> 200 body/header divergences.

## Steps to Reproduce
1. git_clone() the repo and boot the emulator built from that checkout.
2. Replay the wire corpus: replay_wire_corpus().
3. Cause 1: replay fixture geo-routes-optimize-waypoints-basic-success, step task#1 - POST /v2/optimize-waypoints with an Origin, a Destination and two named intermediate waypoints. Compare $.Connections[*].From/.To against the recorded chain: the emulator visits the waypoints in the order submitted (space-needle before pioneer-square) while the recording visits pioneer-square first, and every $.Connections[*].Distance/.TravelDuration plus $.Distance, $.Duration and $.TimeBreakdown.TravelDuration differ. The same cluster reproduces on geo-routes-optimize-waypoints-duplicate-ids-rejected#task#2.
4. Cause 2: replay fixture geo-routes-optimize-waypoints-appointment-without-service-duration-rejected, step task#1 - a valid request whose Waypoints omit Id. The generated ids are the expected 'Waypoint<index>' form, but the chain comes back Origin -> Waypoint0 -> Waypoint2 -> Waypoint1 -> Destination instead of the recorded Origin -> Waypoint1 -> Waypoint0 -> Waypoint2 -> Destination, and the x-amz-geo-pricing-bucket response header is 'Advanced' instead of 'Premium'.
5. Cause 3: replay fixture geo-routes-optimize-waypoints-origin-only-rejected, step task#2 - a tour with a single intermediate stop, where no re-ordering is possible. Observe $.Connections[0].Distance/.TravelDuration and the identical top-level $.Distance/$.Duration/$.TimeBreakdown.TravelDuration all diverging from the recorded routed values.
6. Vary the request to confirm the rules rather than the recorded numbers: change OptimizeSequencingFor between FastestRoute and ShortestRoute and confirm the returned sequence can change; permute the order of the Waypoints list and confirm the returned sequence does NOT simply follow the submitted order.
7. The fix is confirmed when all three causes are closed and all four affected steps replay clean: geo-routes-optimize-waypoints-basic-success#task#1, geo-routes-optimize-waypoints-duplicate-ids-rejected#task#2, geo-routes-optimize-waypoints-appointment-without-service-duration-rejected#task#1 and geo-routes-optimize-waypoints-origin-only-rejected#task#2.
