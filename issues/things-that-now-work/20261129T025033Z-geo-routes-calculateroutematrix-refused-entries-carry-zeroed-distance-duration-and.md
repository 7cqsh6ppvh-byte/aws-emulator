Issue-Source: trace-sweep-divergence
Issue-Trace: geo-routes-calculate-route-matrix-basic-success
Issue-Step: task#1
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: geo-routes-calculate-route-matrix-basic-success geo-routes-calculate-route-matrix-every-pair-outside-boundary-answers-full-error-matrix geo-routes-calculate-route-matrix-refused-entries-follow-request-order
Issue-Shape-Id: com.amazonaws.georoutes#RoutesService
Issue-Key: geo-routes|CalculateRouteMatrix|2xx->2xx|$.RouteMatrix[*][*].Distance
Issue-Key: geo-routes|CalculateRouteMatrix|2xx->2xx|$.RouteMatrix[*][*].Duration
Issue-Commit: 0fe04ee0963d1471235c742b1c66ed96c148a0f1

# CalculateRouteMatrix: refused entries carry zeroed Distance/Duration and reachable pairs return synthesized values

> _Note: this issue was identified against the code base at commit `0fe04ee0963d1471235c742b1c66ed96c148a0f1`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CalculateRouteMatrix

## Description
geo-routes answers CalculateRouteMatrix (POST /v2/route-matrix) with HTTP 200 and a structurally valid body on every affected step, so no status, error code or error message diverges; the divergence is entirely in the RouteMatrix entries. Two faults are shared across the four clusters: (a) a RouteMatrixEntry that carries an Error code is serialized WITH Distance and Duration set to 0 instead of omitting both members, so a refused pair is indistinguishable on the wire from a zero-cost reachable pair; and (b) for reachable pairs the Distance and Duration are not derived from a road-network routing of the origin/destination pair, so every cell disagrees with the recording and the two members disagree with each other (the implied average speeds are not self-consistent). This bundle carries FOUR causes; all four must be closed before submitting.

NOTE ON RELATED ISSUES: the open issue 20261125T151644Z-geo-routes-optimizewaypoints-returns-the-requested-waypoint-order-rather-than.md records synthesized distances/durations on OptimizeWaypoints, and 20261127T083515Z-geo-routes-road-snapping-still-synthesized-positions-quantized.md records synthesized geometry on CalculateRoutes/SnapToRoads. Neither covers CalculateRouteMatrix: replay reports owned_by [] for all four clusters below. The open issue 20261127T164020Z-location-calculateroutematrix-stub.md is a stub issue for a DIFFERENT service (location), not geo-routes.

=== Cause 1 of 4: reachable-pair Distance and Duration are synthesized rather than routed ===
AWS: Smithy com.amazonaws.georoutes#CalculateRouteMatrix, POST /v2/route-matrix, success 200 (codeDefaulted); modeled errors ValidationException 400, AccessDeniedException 403, ThrottlingException 429, InternalServerException 500 — none exercised here, both sides answer 200. Output RouteMatrix (required) is a list of RouteMatrixRow, itself a list of RouteMatrixEntry, documented 'Each row corresponds to one entry in Origins. Each entry in the row corresponds to the route from that entry in Origins to an entry in Destination positions.' RouteMatrixEntry.Distance (DistanceMeters, long, @range 0..4294967295, @sensitive) is 'The total distance of travel for the route'; .Duration (DurationSeconds, long, same range, @sensitive) is 'The expected duration of travel for the route. Unit: seconds'. So each cell is the cost of an actual route between that origin/destination pair, and Distance and Duration describe the SAME route. The recorded matrix is internally consistent in exactly that way: 22249 m / 976 s (~82 km/h, a freeway pair), 54104 m / 2047 s (~95 km/h), 27518 m / 1247 s, 59553 m / 2354 s — longer distances take proportionally longer.
Emulator: every one of the four cells diverges on both members, and the two members diverge in opposite directions, so the pair is not a rescaling of the recorded route: [0][0] Distance 21770 (expected 22249) with Duration 1766 (expected 976) — distance slightly SHORTER but duration 81% LONGER, an implied ~44 km/h; [0][1] 48333 / 2805 against 54104 / 2047; [1][0] 26266 / 1320 against 27518 / 1247; [1][1] 58950 / 2303 against 59553 / 2354. Hypothesis: the handler computes a straight-line (or otherwise geometric) distance between the two coordinates and multiplies it by a fixed nominal speed per cell rather than routing the pair, so neither member tracks the road network and their ratio is not a travel speed; the model states only the members' meaning and units, and the recording only shows the values, so the emulator's formula is recorded behavior only.
Why: the matrix exists to let a client rank or select origin/destination pairs by travel cost. Durations that are wrong by ~80% on one pair and ~6% on another reorder that ranking, so a client picking the nearest depot, fitting deliveries into a time window, or costing a fleet assignment selects the wrong pair while receiving a clean 200 with plausible in-range longs — the failure is silent.
Fix: the CalculateRouteMatrix handler's cost computation in the geo-routes service crate (services/service-com-amazonaws-georoutes-routesservice) — derive each cell's Distance and Duration from one routing of that origin/destination pair over the road network (honouring TravelMode/TravelModeOptions/Traffic/OptimizeRoutingFor) so that the two members describe the same route, instead of synthesizing each independently.
Traces: geo-routes-calculate-route-matrix-basic-success#task#1 (8 diverging keys; affected_count 1).

=== Cause 2 of 4: an all-refused matrix emits Distance 0 / Duration 0 in every entry instead of omitting them ===
AWS: same operation. RouteMatrixEntry.Error (RouteMatrixErrorCode enum: NoMatch, NoMatchDestination, NoMatchOrigin, NoRoute, OutOfBounds, OutOfBoundsDestination, OutOfBoundsOrigin, Other, Violation) is 'Error code that occurred during calculation of the route', and CalculateRouteMatrixResponse.ErrorCount (required, @range min 0) counts those entries. Distance and Duration are modeled @required with @default 0, but the recording shows AWS does NOT put them on the wire for an entry that carries an Error: when no route was calculated there is no distance or duration to report, and the members are absent from every refused cell. That absence is the wire contract the recording establishes (recorded behavior for the serialization of a defaulted member; the model states only the default value).
Emulator: for a request whose every origin/destination pair lies outside the RoutingBoundary, all six cells of the 2x3 matrix come back with Distance: 0 and Duration: 0 present alongside the Error code — twelve 'unexpected_present (expected None, got 0)' keys, the entire matrix. Status is 200 on both sides and the Error codes themselves match, so the only divergence is the two members that should have been omitted.
Why: 0 is a legal, in-range value for both members, so a client cannot distinguish 'refused, no route exists' from 'reachable at zero cost'. The standard client pattern — read Distance/Duration and only consult Error when they are missing — therefore treats every unreachable pair as the CHEAPEST pair in the matrix and selects it, inverting the ranking the call was made to produce. Clients that deserialize into a non-optional numeric also lose the ability to test presence at all.
Fix: the CalculateRouteMatrix response serializer in the geo-routes service crate — omit Distance and Duration from a RouteMatrixEntry whenever Error is set, rather than emitting the modeled default 0 for a required-with-default member.
Traces: geo-routes-calculate-route-matrix-every-pair-outside-boundary-answers-full-error-matrix#task#2 (12 diverging keys; affected_count 1).

=== Cause 3 of 4: the same zeroed refused entries in a mixed matrix, where only some cells are refused ===
AWS: as Cause 2 — a RouteMatrixEntry carrying an Error code is recorded with neither Distance nor Duration, while the reachable cells in the same matrix carry both. The recording for this step refuses exactly three of the six cells ([0][1], [1][0], [1][2]) and leaves the other three populated, which is what lets a client tell refused cells from reachable ones positionally: the row/column index, not the value, identifies the pair, and the absence of the two members identifies the refusal.
Emulator: answers 200 with the correct Error codes in the correct cells, but each of those three refused cells additionally carries Distance: 0 and Duration: 0 — six 'unexpected_present (expected None, got 0)' keys at $.RouteMatrix[0][1], $.RouteMatrix[1][0] and $.RouteMatrix[1][2]. This is the mixed-matrix form of Cause 2's fault and is reported as a separate cluster (distinct fixture, distinct key set).
Why: in a mixed matrix the damage is worse than in an all-refused one: the refused cells now read as the zero-cost minimum of a matrix that also contains genuine costs, so a client taking the minimum over a row always picks a pair that cannot be routed, and an ErrorCount-unaware client never notices.
Fix: same component as Cause 2 (the CalculateRouteMatrix entry serializer in the geo-routes service crate); the omission must be driven by the presence of Error on each entry individually, not by whether the whole matrix failed.
Traces: geo-routes-calculate-route-matrix-refused-entries-follow-request-order#task#1 (6 diverging keys; affected_count 1).

=== Cause 4 of 4: the same zeroed refused entries for a different refusal pattern in the same fixture ===
AWS: as Causes 2 and 3. This step submits a different origin/destination ordering, so the refusals fall in different cells ([0][1], [0][2], [1][0]); AWS again omits Distance and Duration from exactly those three cells, confirming the rule is per-entry and follows request order rather than being tied to fixed positions.
Emulator: answers 200 with the refusals in the right cells but again emits Distance: 0 and Duration: 0 in all three — six 'unexpected_present (expected None, got 0)' keys at $.RouteMatrix[0][1], $.RouteMatrix[0][2] and $.RouteMatrix[1][0]. Together with Cause 3 this shows the defect tracks whichever entries are refused, i.e. it is in the per-entry serialization path and not in one fixture's data.
Why: as Cause 3 — a refused pair is reported as a zero-cost pair, so any per-row or whole-matrix minimum/selection a client performs resolves to an unroutable pair.
Fix: same component as Causes 2 and 3; fixing the per-entry omission closes this cluster and Causes 2 and 3 together, but each must be replayed because each exercises a different refusal pattern.
Traces: geo-routes-calculate-route-matrix-refused-entries-follow-request-order#task#2 (6 diverging keys; affected_count 1).

All distances, durations and cell indexes quoted above are the recordings' and the emulator's values, used as examples. The requirements are the rules: a RouteMatrixEntry that carries an Error code puts neither Distance nor Duration on the wire; a reachable entry's Distance and Duration are both derived from one routing of that origin/destination pair, so they are mutually consistent and reflect the road network and the requested travel mode and traffic options.

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout: emulator_up true ('/__admin/health answered 200 and the :43295 data listener accepts'), 17 fixtures replayed, 30 steps total, 10 passed, 20 mismatched, 0 errored, 0 blocked, score 33.3%, 14 divergence clusters. All four clusters below report expected_status 200, actual_status 200, verdict 'mismatch', stub_path '' and owned_by [] — they are net-new and unowned.

Cause 1 — fixture geo-routes-calculate-route-matrix-basic-success, step task#1 (divergence_key service=geo-routes|CalculateRouteMatrix|status=200->200|keys=$.RouteMatrix[0][0].Distance,$.RouteMatrix[0][0].Duration,$.RouteMatrix[0][1].Distance,$.RouteMatrix[0][1].Duration,$.RouteMatrix[1][0].Distance,$.RouteMatrix[1][0].Duration,$.RouteMatrix[1][1].Distance,$.RouteMatrix[1][1].Duration):
  $.RouteMatrix[0][0].Distance: expected 22249, got 21770
  $.RouteMatrix[0][0].Duration: expected 976,   got 1766
  $.RouteMatrix[0][1].Distance: expected 54104, got 48333
  $.RouteMatrix[0][1].Duration: expected 2047,  got 2805
  $.RouteMatrix[1][0].Distance: expected 27518, got 26266
  $.RouteMatrix[1][0].Duration: expected 1247,  got 1320
  $.RouteMatrix[1][1].Distance: expected 59553, got 58950
  $.RouteMatrix[1][1].Duration: expected 2354,  got 2303
  Internal inconsistency: cell [0][0] is returned ~2% shorter than recorded but ~81% slower (implied ~44 km/h against the recorded ~82 km/h), while [1][1] is ~1% shorter and ~2% faster — the two members are not a consistent rescaling of one route.

Cause 2 — fixture geo-routes-calculate-route-matrix-every-pair-outside-boundary-answers-full-error-matrix, step task#2 (divergence_key keys=$.RouteMatrix[0][0..2].{Distance,Duration},$.RouteMatrix[1][0..2].{Distance,Duration}): all twelve keys report 'unexpected_present (expected None, got 0)' — every cell of the 2x3 matrix carries Distance 0 and Duration 0 where the recording has the members absent. Error codes and ErrorCount replay clean.

Cause 3 — fixture geo-routes-calculate-route-matrix-refused-entries-follow-request-order, step task#1:
  $.RouteMatrix[0][1].Distance / .Duration: unexpected_present (expected None, got 0)
  $.RouteMatrix[1][0].Distance / .Duration: unexpected_present (expected None, got 0)
  $.RouteMatrix[1][2].Distance / .Duration: unexpected_present (expected None, got 0)
  The other three cells of the matrix replay clean, so this is a per-entry serialization fault, not a whole-response one.

Cause 4 — fixture geo-routes-calculate-route-matrix-refused-entries-follow-request-order, step task#2:
  $.RouteMatrix[0][1].Distance / .Duration: unexpected_present (expected None, got 0)
  $.RouteMatrix[0][2].Distance / .Duration: unexpected_present (expected None, got 0)
  $.RouteMatrix[1][0].Distance / .Duration: unexpected_present (expected None, got 0)
  Different refused cells than Cause 3 for a different request ordering, same emitted zeros.

Model references used (services/service-com-amazonaws-georoutes-routesservice/smithy-model/com-amazonaws-georoutes-routesservice.json): CalculateRouteMatrix — POST /v2/route-matrix, success 200 (codeDefaulted), @readonly; input Origins/Destinations required @length min 1, RoutingBoundary, TravelMode, TravelModeOptions, Traffic, OptimizeRoutingFor; output RouteMatrix (required), RoutingBoundary (required), ErrorCount (Integer, required, @range min 0), PricingBucket (httpHeader x-amz-geo-pricing-bucket, required); errors ValidationException 400 | AccessDeniedException 403 | ThrottlingException 429 | InternalServerException 500. Shapes RouteMatrix (list of RouteMatrixRow) / RouteMatrixRow (list of RouteMatrixEntry) / RouteMatrixEntry.Distance (DistanceMeters long, required, @default 0, @range 0..4294967295, @sensitive, 'The total distance of travel for the route'), .Duration (DurationSeconds long, required, @default 0, same range, @sensitive, 'The expected duration of travel for the route. Unit: seconds'), .Error (RouteMatrixErrorCode, 'Error code that occurred during calculation of the route'); RouteMatrixErrorCode values NoMatch, NoMatchDestination, NoMatchOrigin, NoRoute, OutOfBounds, OutOfBoundsDestination, OutOfBoundsOrigin, Other, Violation.

No status, error-code or error-message divergence is involved in any cause: every step answered HTTP 200 on both sides and no modeled error was exercised. The RoutingBoundary echo, ErrorCount, the Error codes themselves and the x-amz-geo-pricing-bucket header replay clean on these four steps.

## Steps to Reproduce
1. git_clone() the repo and boot the emulator built from that checkout.
2. Replay the wire corpus (replay_wire_corpus()).
3. Cause 1: fixture geo-routes-calculate-route-matrix-basic-success, step task#1 — POST /v2/route-matrix (CalculateRouteMatrix) with the recorded 2 Origins x 2 Destinations. Read $.RouteMatrix[i][j].Distance and .Duration for all four cells and check (a) each against the recorded cell and (b) each cell's Distance/Duration ratio for self-consistency against the other cells. Observe cell [0][0] returned ~2% shorter but ~81% slower than recorded, i.e. the two members do not describe one route.
4. Cause 2: fixture geo-routes-calculate-route-matrix-every-pair-outside-boundary-answers-full-error-matrix, step task#2 — POST /v2/route-matrix with a RoutingBoundary that excludes every origin/destination pair. Every cell must carry its Error code (OutOfBounds family) and must NOT contain the keys 'Distance' or 'Duration' at all. Observe all six cells carrying Distance: 0 and Duration: 0.
5. Cause 3: fixture geo-routes-calculate-route-matrix-refused-entries-follow-request-order, step task#1 — POST /v2/route-matrix with a mix of routable and refused pairs. Assert that exactly the refused cells ([0][1], [1][0], [1][2]) omit Distance and Duration while the reachable cells carry both. Observe the refused cells carrying Distance: 0 / Duration: 0, so a row-minimum over the matrix resolves to an unroutable pair.
6. Cause 4: same fixture, step task#2 — submit the recorded alternative ordering and repeat the assertion of step 5 for its refused cells ([0][1], [0][2], [1][0]); the same zeros appear, confirming the fault follows whichever entries are refused.
7. The bundle is fixed when all four clusters replay clean: no RouteMatrixEntry carrying an Error code puts Distance or Duration on the wire, and every reachable cell's Distance and Duration come from a single road-network routing of that origin/destination pair.
