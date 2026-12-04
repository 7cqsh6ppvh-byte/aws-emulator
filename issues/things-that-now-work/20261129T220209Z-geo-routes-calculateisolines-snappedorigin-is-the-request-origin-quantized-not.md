Issue-Source: trace-sweep-divergence
Issue-Trace: geo-routes-calculate-isolines-distance-threshold
Issue-Step: task#1
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: geo-routes-calculate-isolines-distance-threshold
Issue-Shape-Id: com.amazonaws.georoutes#RoutesService
Issue-Key: geo-routes|CalculateIsolines|2xx->2xx|$.SnappedOrigin[*]
Issue-Commit: f104537a1aab27d6beff8f7f179845ff627d34ba

# CalculateIsolines SnappedOrigin is the request origin quantized, not the road-snapped position

> _Note: this issue was identified against the code base at commit `f104537a1aab27d6beff8f7f179845ff627d34ba`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CalculateIsolines

## Description
=== Cause 1 of 1: CalculateIsolines reports SnappedOrigin as the submitted origin rounded/perturbed rather than the position snapped onto the road network ===
AWS: Smithy com.amazonaws.georoutes#CalculateIsolines (POST /v2/isolines, 200) returns SnappedOrigin as a Position (com.amazonaws.georoutes#Position: list of Double, @length min 2 max 2, sensitive, documented '[longitude, latitude]' in WGS 84), alongside @required Isolines, @required IsolineGeometryFormat and @required PricingBucket. The member exists precisely because the service moves the caller's Origin onto the nearest routable road segment before computing the isoline; the input Origin is a separate member. Recorded behavior only for the snapping rule: the recorded SnappedOrigin is displaced from the submitted Origin onto the road centreline and carries full double precision (seven decimal places, e.g. -122.3421045 / 47.6097019), and it is the point the returned isoline geometry is grown from.
Emulator: SnappedOrigin is not a snapped point at all. The longitude comes back as the submitted origin value unchanged and the latitude as that value pushed onto a fixed grid - $.SnappedOrigin[0] got -122.3421 where the recording has -122.3421045, and $.SnappedOrigin[1] got 47.609664 where the recording has 47.6097019. The status is 200 and the member is present with the right arity, so only the value diverges. Hypothesis: the handler echoes the request Origin and quantizes it (a rounding/grid step) instead of projecting it onto the nearest road segment.
Why: a client uses SnappedOrigin to show the user where the service actually started measuring from, and to re-issue follow-up calls (CalculateRoutes, a second isoline) from the same anchor. An echoed-and-quantized value puts that anchor off the road - typically mid-block or inside a building footprint - so the displayed start marker disagrees with AWS, follow-up calls anchored on it snap somewhere else again, and any client that asserts the returned origin lies on a routable segment fails against the emulator while passing against AWS. The same quantization also means the value does not move when the caller's origin moves by less than the grid step, hiding genuine input differences.
Fix: the CalculateIsolines handler in the geo-routes service crate - resolve Origin against the routing graph and return the resulting road-snapped coordinate (at full double precision, unrounded) as SnappedOrigin, and grow the isoline from that same point, rather than echoing and rounding the request coordinate.
Traces: geo-routes-calculate-isolines-distance-threshold#task#1 (representative and sole member, affected_count 1).

Related issues: open issue 20261127T083515Z-geo-routes-road-snapping-still-synthesized-positions-quantized.md covers the same class of defect for CalculateRoutes and SnapToRoads and owns those clusters, but replay reports owned_by EMPTY for this CalculateIsolines cluster, so its replay pointer does not bind this step and it must be re-replayed here. The earlier CalculateIsolines SnappedOrigin issues (20261114T030203Z-geo-routes-calculateisolines-snappedorigin-is-the-request-origin-rounded-not.md, 20261123T182046Z-geo-routes-calculateisolines-snappedorigin-is-the-request-origin-rounded-instead.md, 20261103T145348Z-geo-routes-calculateisolines-response-synthesis-diverges-departuretime-omitted-origin-not.md) are RESOLVED and so cover nothing: the divergence is present again at this commit.

## Evidence
Replay of corpus simparity-wire-aws-v1 against the emulator built from this checkout: emulator_up true, bootstrap_signal false, score_pct 33.3, 30 steps total, 10 passed, 20 mismatched, 14 divergence clusters.

fixture geo-routes-calculate-isolines-distance-threshold, step task#1 - verdict 'mismatch', service geo-routes, operation CalculateIsolines, expected_status 200, actual_status 200, affected_count 1, stub_path empty, owned_by empty:
  $.SnappedOrigin[0]: value_mismatch (expected -122.3421045, got -122.3421)
  $.SnappedOrigin[1]: value_mismatch (expected 47.6097019, got 47.609664)
divergence_key: service=geo-routes|CalculateIsolines|status=200->200|keys=$.SnappedOrigin[0],$.SnappedOrigin[1]

Reading: the emitted longitude is exactly the request's origin longitude (-122.3421) while AWS's is displaced to -122.3421045, and the emitted latitude (47.609664) is a grid-quantized form rather than the road-centreline value 47.6097019. Requirement: SnappedOrigin is the request Origin resolved onto the nearest routable road segment, returned at full double precision - the particular Seattle coordinates above are this recording's values and not part of the requirement; what is required is that the member be a snapped point rather than the echoed/rounded input.

## Steps to Reproduce
1. git_clone() the repo and boot the emulator built from that checkout.
2. Replay the wire corpus: replay_wire_corpus().
3. Replay fixture geo-routes-calculate-isolines-distance-threshold, step task#1 - POST /v2/isolines with an Origin that is near but not exactly on a road segment and a distance threshold in Thresholds.
4. Read $.SnappedOrigin in the 200 response: the emulator returns the submitted longitude unchanged and the latitude on a fixed grid (-122.3421 / 47.609664) where AWS returns the road-snapped point (-122.3421045 / 47.6097019).
5. Vary the submitted Origin by a sub-grid amount and observe that the emulator's SnappedOrigin does not move onto a road segment - it tracks the input rather than the network.
6. The fix is confirmed when SnappedOrigin is a road-snapped coordinate at full double precision, the isoline geometry is grown from that point, and geo-routes-calculate-isolines-distance-threshold#task#1 replays clean.
