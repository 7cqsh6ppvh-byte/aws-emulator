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
Issue-Commit: f104537a1aab27d6beff8f7f179845ff627d34ba

# OptimizeWaypoints sequence, generated waypoint ids and tour metrics are synthesized from the request instead of routed

> _Note: this issue was identified against the code base at commit `f104537a1aab27d6beff8f7f179845ff627d34ba`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
OptimizeWaypoints

## Description
geo-routes answers OptimizeWaypoints (POST /v2/optimize-waypoints) with a structurally valid 200 body, but the body is manufactured from the request rather than computed over a road network: the stops come back in the order they were submitted instead of an optimized sequence, every per-connection Distance/TravelDuration (and therefore every aggregate total) is a geometric estimate rather than a routed value, and waypoints the caller did not name are labelled with their bare request index instead of the id AWS generates. This bundle carries THREE causes.

=== Cause 1 of 3: the returned visiting sequence is the request order and the connection metrics/totals are straight-line estimates ===
AWS: Smithy com.amazonaws.georoutes#OptimizeWaypoints takes OptimizeSequencingFor (enum WaypointOptimizationSequencingObjective) and returns @required Connections (WaypointOptimizationConnectionList), @required OptimizedWaypoints, @required Distance (DistanceMeters, long, range 0..4294967295), @required Duration (DurationSeconds) and @required TimeBreakdown (WaypointOptimizationTimeBreakdown with @required TravelDuration/WaitDuration/RestDuration/ServiceDuration). WaypointOptimizationConnection is documented '<p>This contains information such as distance and duration from one waypoint to the next waypoint in the sequence.</p>' with @required From/To (WaypointId) chaining Origin -> ... -> Destination in the OPTIMIZED order, plus @required Distance ('Distance of the step') and @required TravelDuration ('Total duration. Unit: seconds'). Recorded behavior only for the actual sequencing and the metric values: the recording reorders the submitted stops (the second submitted stop is visited first, so Connections[0].To is that stop and the chain continues through the other), and each Connections[*].Distance/TravelDuration is a road-network value for that leg, with the top-level Distance/Duration and TimeBreakdown.TravelDuration being the sums of those leg values.
Emulator: the chain is emitted in the order the waypoints were submitted, so the From/To tokens occupy different chain positions than the recording does ($.Connections[0].To got 'space-needle' where the recording has 'pioneer-square'; $.Connections[1].From/.To got 'space-needle'/'pioneer-square' where the recording has 'pioneer-square'/'space-needle'), and every metric diverges by an amount consistent with a great-circle/haversine estimate rather than a routed path (leg Distance got 1754 vs 1631 and 3718 vs 3144 metres; leg TravelDuration got 316 vs 312 and 670 vs 508 seconds; the totals follow: $.Distance 5472 vs 4775, $.Duration 986 vs 820, $.TimeBreakdown.TravelDuration 986 vs 820). Status is 200 both sides, so the shape is right and only the sequencing and the numbers are wrong. Hypothesis: the handler emits the input Waypoints list verbatim and fills each leg from the straight-line distance between consecutive positions divided by a constant speed.
Why: the entire point of this operation is the order. A dispatcher that drives the returned Connections chain sends the driver to the stops in the order they happened to be typed, and the ETA it shows the customer is derived from a straight-line estimate, so arrival times, cost-per-mile billing and feasibility checks against driver hours are all computed on numbers AWS would not have returned. A client comparing the optimized total against the unoptimized one sees no improvement at all.
Fix: the OptimizeWaypoints handler in the geo-routes service crate - sequence the waypoints against the routing graph honoring OptimizeSequencingFor, and take each connection's Distance/TravelDuration from the routed leg, then derive Distance/Duration/TimeBreakdown by summation of those legs instead of from point-to-point geometry.
Traces: geo-routes-optimize-waypoints-basic-success#task#1 (representative, affected_count 2; also geo-routes-optimize-waypoints-duplicate-ids-rejected#task#2).

=== Cause 2 of 3: waypoints submitted without an Id are labelled with the bare request index instead of AWS's generated 'Waypoint<n>' id ===
AWS: WaypointOptimizationWaypoint.Id is OPTIONAL (WaypointId, @length 1..100, @pattern ^[^,;!]+$), while WaypointOptimizationOptimizedWaypoint.Id and WaypointOptimizationConnection.From/.To are @required - so the service must synthesize an id for an unnamed waypoint. Recorded behavior only for the synthesized form: it is the literal prefix 'Waypoint' followed by the waypoint's zero-based position in the request Waypoints list ('Waypoint0', 'Waypoint1', 'Waypoint2'), used consistently in OptimizedWaypoints[*].Id and in the Connections chain's From/To. The prefix is fixed text; the index is a value taken from the request.
Emulator: it emits the bare decimal index as the id - $.Connections[0].To got '0' vs 'Waypoint1', $.Connections[1].From/.To got '0'/'2' vs 'Waypoint1'/'Waypoint0', $.Connections[2].From/.To got '2'/'1' vs 'Waypoint0'/'Waypoint2' - and because the visiting sequence also differs (Cause 1), each OptimizedWaypoints entry is reported both missing and extra: the recording's slots carry Ids 'Waypoint1','Waypoint0','Waypoint2' against positions [-0.1357,51.5101], [-0.1195,51.5033], [-0.0997,51.5079], while the emulator's carry '0','2','1' against those positions in a different order.
Why: the generated id is the only handle a client has on an unnamed stop, and it is the join key between OptimizedWaypoints and Connections. A caller that correlates the plan back to its input by the AWS-generated id finds no such entry, and a manifest or audit log keyed on those ids is not interchangeable between emulator and AWS.
Fix: the OptimizeWaypoints handler in the geo-routes service crate - when Waypoints[n].Id is absent, generate 'Waypoint' + n and use that same token everywhere the response names the waypoint (OptimizedWaypoints[*].Id, Connections[*].From/.To, ImpedingWaypoints[*].Id). Open issue 20261127T092654Z-geo-routes-optimizewaypoints-diverges-on-appointment-validation-impeding-waypoint-reporting.md describes the same symptom but does NOT own this cluster (replay reports owned_by empty for it, so its replay pointer does not bind this step); it must be re-replayed here.
Traces: geo-routes-optimize-waypoints-appointment-without-service-duration-rejected#task#1 (affected_count 1).

=== Cause 3 of 3: the single-leg tour (origin to destination, no intermediate waypoints) also carries estimated rather than routed metrics ===
AWS: with no Waypoints to sequence, the response still carries @required Connections (one Origin -> Destination entry), @required Distance, @required Duration and @required TimeBreakdown; Connections[0].Distance/TravelDuration are the routed leg, and the totals equal that leg. Recorded behavior only for the values: the recording's leg distance and travel duration are road-network values and the top-level Distance/Duration/TimeBreakdown.TravelDuration repeat them exactly.
Emulator: the single leg's metrics are the geometric estimate, so both the leg and every aggregate diverge ($.Connections[0].Distance got 1327 vs 1227 metres, $.Connections[0].TravelDuration got 239 vs 241 seconds, $.Distance 1327 vs 1227, $.Duration 239 vs 241, $.TimeBreakdown.TravelDuration 239 vs 241). This confirms the defect is in the metric derivation itself and not only in the sequencing: it shows up where there is nothing to sequence.
Why: a client that uses OptimizeWaypoints for a trivial two-point tour - a very common sanity path - gets a distance and duration that disagree with CalculateRoutes for the same pair and with AWS, so quoting, billing-by-distance and SLA checks are wrong even in the degenerate case.
Fix: same component as Cause 1 - the OptimizeWaypoints handler's metric derivation in the geo-routes service crate; the Origin -> Destination leg must come from the routed path, and the totals and TimeBreakdown from that leg.
Traces: geo-routes-optimize-waypoints-origin-only-rejected#task#2 (affected_count 1).

Related issues: the open OptimizeWaypoints issue above covers appointment validation, impeding-waypoint reporting and the pricing-bucket header, not these three clusters. 20261125T151644Z-geo-routes-optimizewaypoints-returns-the-requested-waypoint-order-rather-than.md and 20261116T014451Z-geo-routes-optimizewaypoints-per-connection-distance-and-travelduration-are-straight.md are RESOLVED and therefore cover nothing here - the sequencing and metric defects are still present at this commit.

## Evidence
Replay of corpus simparity-wire-aws-v1 against the emulator built from this checkout: emulator_up true, bootstrap_signal false, score_pct 33.3, 30 steps total, 10 passed, 20 mismatched, 14 divergence clusters. All three causes are verdict 'mismatch', service geo-routes, operation OptimizeWaypoints, expected_status 200 / actual_status 200, stub_path empty and owned_by empty.

Cause 1 - fixture geo-routes-optimize-waypoints-basic-success, step task#1 (affected_count 2, other member geo-routes-optimize-waypoints-duplicate-ids-rejected#task#2):
  $.Connections[0].To: expected 'pioneer-square', got 'space-needle'
  $.Connections[0].Distance: expected 1631, got 1754
  $.Connections[0].TravelDuration: expected 312, got 316
  $.Connections[1].From: expected 'pioneer-square', got 'space-needle'
  $.Connections[1].To: expected 'space-needle', got 'pioneer-square'
  $.Connections[1].Distance: expected 3144, got 3718
  $.Connections[1].TravelDuration: expected 508, got 670
  $.Distance: expected 4775, got 5472
  $.Duration: expected 820, got 986
  $.TimeBreakdown.TravelDuration: expected 820, got 986
divergence_key: service=geo-routes|OptimizeWaypoints|status=200->200|keys=$.Connections[0].Distance,$.Connections[0].To,$.Connections[0].TravelDuration,$.Connections[1].Distance,$.Connections[1].From,$.Connections[1].To,$.Connections[1].TravelDuration,$.Distance,$.Duration,$.TimeBreakdown.TravelDuration
Requirement: the chain order is the optimized sequence (not the request order) and each leg's Distance/TravelDuration is the routed value, with the totals and TimeBreakdown.TravelDuration their sum. The stop names and the specific metres/seconds above are this recording's values, not the requirement.

Cause 2 - fixture geo-routes-optimize-waypoints-appointment-without-service-duration-rejected, step task#1 (affected_count 1):
  $.Connections[0].To: expected 'Waypoint1', got '0'
  $.Connections[1].From: expected 'Waypoint1', got '0'
  $.Connections[1].To: expected 'Waypoint0', got '2'
  $.Connections[2].From: expected 'Waypoint0', got '2'
  $.Connections[2].To: expected 'Waypoint2', got '1'
  $.Connections[3].From: expected 'Waypoint2', got '1'
  $.OptimizedWaypoints[1..3]: reported both missing and extra - expected Ids 'Waypoint1','Waypoint0','Waypoint2' with Positions [-0.1357,51.5101], [-0.1195,51.5033], [-0.0997,51.5079]; got Ids '0','2','1' with Positions [-0.1195,51.5033], [-0.0997,51.5079], [-0.1357,51.5101]
divergence_key: service=geo-routes|OptimizeWaypoints|status=200->200|keys=$.Connections[0].To,...,$.OptimizedWaypoints[3],$headers.x-amz-geo-pricing-bucket
Requirement: an unnamed waypoint is reported as 'Waypoint' + its zero-based request index, consistently across OptimizedWaypoints and Connections. The indices 0/1/2 and the London coordinates are this request's values.

Cause 3 - fixture geo-routes-optimize-waypoints-origin-only-rejected, step task#2 (affected_count 1):
  $.Connections[0].Distance: expected 1227, got 1327
  $.Connections[0].TravelDuration: expected 241, got 239
  $.Distance: expected 1227, got 1327
  $.Duration: expected 241, got 239
  $.TimeBreakdown.TravelDuration: expected 241, got 239
divergence_key: service=geo-routes|OptimizeWaypoints|status=200->200|keys=$.Connections[0].Distance,$.Connections[0].TravelDuration,$.Distance,$.Duration,$.TimeBreakdown.TravelDuration
Requirement: with no intermediate waypoints the single Origin -> Destination connection and the totals carry the routed distance and travel duration; the metres and seconds quoted are this recording's values.

## Steps to Reproduce
1. git_clone() the repo and boot the emulator built from that checkout.
2. Replay the wire corpus: replay_wire_corpus().
3. Cause 1: replay fixture geo-routes-optimize-waypoints-basic-success, step task#1 - POST /v2/optimize-waypoints with an Origin, a Destination and two named Waypoints whose optimal visiting order is NOT the submitted order. Observe the Connections chain emitted in submitted order ($.Connections[0].To 'space-needle' where AWS has 'pioneer-square') and every leg/total metric differing from the recording. Re-run with the two waypoints swapped in the request and confirm the emulator's order follows the request rather than the optimum.
4. Cause 2: replay fixture geo-routes-optimize-waypoints-appointment-without-service-duration-rejected, step task#1 - the same operation with Waypoints that omit Id. Observe $.OptimizedWaypoints[*].Id and $.Connections[*].From/.To carrying '0','1','2' where AWS carries 'Waypoint0','Waypoint1','Waypoint2'.
5. Cause 3: replay fixture geo-routes-optimize-waypoints-origin-only-rejected, step task#2 - a request with Origin and Destination and no intermediate Waypoints. Observe $.Connections[0].Distance/.TravelDuration and the top-level $.Distance/$.Duration/$.TimeBreakdown.TravelDuration differing from the recorded routed values.
6. The fix is confirmed when the optimized sequence, the generated 'Waypoint<n>' ids and the routed leg/total metrics all match, and all four fixture steps replay clean: geo-routes-optimize-waypoints-basic-success#task#1, geo-routes-optimize-waypoints-duplicate-ids-rejected#task#2, geo-routes-optimize-waypoints-appointment-without-service-duration-rejected#task#1 and geo-routes-optimize-waypoints-origin-only-rejected#task#2.
