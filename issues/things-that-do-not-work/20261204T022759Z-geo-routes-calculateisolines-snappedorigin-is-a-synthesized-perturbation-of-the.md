Issue-Source: trace-sweep-divergence
Issue-Trace: geo-routes-calculate-isolines-distance-threshold
Issue-Step: task#1
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: geo-routes-calculate-isolines-distance-threshold
Issue-Shape-Id: com.amazonaws.georoutes#RoutesService
Issue-Key: geo-routes|CalculateIsolines|2xx->2xx|$.SnappedOrigin[*]
Issue-Commit: 5c85a5d0d5addca26527ae2059e171ed4d5e17c0

# CalculateIsolines SnappedOrigin is a synthesized perturbation of the request Origin, not the road-snapped point

> _Note: this issue was identified against the code base at commit `5c85a5d0d5addca26527ae2059e171ed4d5e17c0`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CalculateIsolines

## Description
=== Cause 1 of 1: CalculateIsolines returns SnappedOrigin as a locally perturbed copy of the submitted Origin instead of the position resolved onto the road network (fixture geo-routes-calculate-isolines-distance-threshold#task#1) ===

AWS: Smithy com.amazonaws.georoutes#CalculateIsolines (POST /v2/isolines, response code 200, codeDefaulted; errors AccessDeniedException 403, ValidationException 400, ThrottlingException 429, InternalServerException 500). Its output member SnappedOrigin targets com.amazonaws.georoutes#Position (list of Double, @length min 2 max 2, @sensitive) and is documented verbatim: "The actual point on the road network used for calculations, which may differ from the requested origin if Origin was not directly on a road." The request's Origin is a separate member (Position, @length min 2 max 2, @sensitive), and SnappedDestination/Origin exist as distinct output members precisely because the service resolves the caller's coordinate onto the routable network before growing the isoline. So the requirement is: SnappedOrigin is the submitted Origin projected onto the nearest routable road segment, returned at full double precision, and it is the anchor the returned Isolines geometry is measured from. Recorded behavior only for the concrete magnitudes: the recording's SnappedOrigin is displaced from the submitted Origin in BOTH axes and carries seven decimal places.

Emulator: the status (200), the member's presence and its arity (2) are all correct — only the value diverges, and it diverges in a way that shows no network resolution happened. The emulator emits a coordinate that tracks the request Origin with a tiny synthesized wobble rather than a snap: $.SnappedOrigin[0] got -122.3421048 where the recording has -122.3421045 (differs in the seventh decimal, i.e. sub-centimetre — far smaller than any real snap onto a road centreline), while $.SnappedOrigin[1] got 47.6096652 where the recording has 47.6097019 (differs in the fifth decimal). The two axes are perturbed by magnitudes that differ by two orders of magnitude and in no consistent direction, which is the signature of a value synthesized from the input coordinate (a hash/offset/quantization step) rather than of a projection onto a segment. Hypothesis: the CalculateIsolines handler derives SnappedOrigin arithmetically from the request Origin instead of resolving it against a road graph, so the returned point is not guaranteed to lie on any routable segment and does not agree with the isoline geometry it is supposed to anchor.

Why: a client reads SnappedOrigin to show the user where the service actually began measuring, to validate that its chosen origin was routable at all, and to re-anchor follow-up calls (a second isoline, or a CalculateRoutes from the same point). Against AWS that point lies on a road; against the emulator it is the user's own coordinate nudged, so the start marker is rendered mid-block or inside a building, a follow-up call anchored on it snaps somewhere else again, and the isoline polygon disagrees with its own stated origin. Any assertion that SnappedOrigin lies on a routable segment, or that it is displaced from the submitted Origin by a real snap distance, passes against AWS and fails here. Because the emitted value is a function of the input, moving the submitted Origin by a sub-snap amount moves SnappedOrigin by the same sub-snap amount instead of leaving it on the same segment — so the member reports input noise rather than network state.

Fix: the CalculateIsolines handler in the geo-routes service crate and the shared origin/destination resolution helper it uses when building CalculateIsolinesResponse — resolve the request Origin against the routing graph and return the resulting road-snapped coordinate, unrounded, at full double precision, and grow the Isolines geometry from that same resolved point. The same helper must serve SnappedDestination. Do not derive the value arithmetically from the request coordinate.

NOTE on prior art: the earlier issues for this exact member — 20261129T220209Z-geo-routes-calculateisolines-snappedorigin-is-the-request-origin-quantized-not.md, 20261123T182046Z-geo-routes-calculateisolines-snappedorigin-is-the-request-origin-rounded-instead.md, 20261114T030203Z-geo-routes-calculateisolines-snappedorigin-is-the-request-origin-rounded-not.md and 20261103T145348Z-geo-routes-calculateisolines-response-synthesis-diverges-departuretime-omitted-origin-not.md — are all RESOLVED and therefore cover nothing; replay at this commit reports owned_by EMPTY and stub_path EMPTY for this cluster, so no open issue binds this step. The open issue 20261201T225742Z-geo-routes-calculateroutes-leg-place-positions-are-the-request-coordinates.md reports the same class of fault (positions synthesized from the request coordinate instead of snapped) for CalculateRoutes' leg Places, and 20261201T225742Z-geo-routes-snaptoroads-returns-synthesized-snap-results-quantized-snappedposition-index.md for SnapToRoads; neither covers CalculateIsolines and neither binds this step. The shape of the divergence has changed since the resolved issues were written — the emitted longitude is no longer an exact echo of the input, it is now a sub-centimetre perturbation of it — so the earlier fix replaced an echo with a different synthesis rather than with a snap.

Traces: geo-routes-calculate-isolines-distance-threshold#task#1 (representative and sole cluster member, affected_count 1).

## Evidence
Replay of corpus simparity-wire-aws-v1 against the emulator built from this checkout: emulator_up true ("/__admin/health answered 200 and the :34873 data listener accepts"), bootstrap_signal false, score_pct 46.7, fixtures_replayed 17, steps_total 30 / steps_passed 14 / steps_mismatched 16 / steps_errored 0 / steps_blocked 0, divergence_count 10, not_implemented 3. geo-routes is bootstrapped (get_bootstrap_status().bootstrapped contains service-com-amazonaws-georoutes-routesservice; pending is empty).

fixture geo-routes-calculate-isolines-distance-threshold, step task#1 — verdict "mismatch", service geo-routes, operation CalculateIsolines, expected_status 200, actual_status 200, affected_count 1, stub_path empty, owned_by EMPTY.
divergence_key: service=geo-routes|CalculateIsolines|status=200->200|keys=$.SnappedOrigin[0],$.SnappedOrigin[1]
detail:
  $.SnappedOrigin[0]: value_mismatch (expected -122.3421045, got -122.3421048)
  $.SnappedOrigin[1]: value_mismatch (expected 47.6097019, got 47.6096652)

Model citation: Smithy com.amazonaws.georoutes#CalculateIsolines — http {method POST, uri /v2/isolines, code 200}; output CalculateIsolinesResponse members Isolines (@required, IsolineList, @length min 1 max 5), IsolineGeometryFormat (@required), PricingBucket (@required, httpHeader x-amz-geo-pricing-bucket), SnappedOrigin and SnappedDestination (Position, list of Double, @length min 2 max 2, @sensitive). CalculateIsolinesResponse$SnappedOrigin documentation: "The actual point on the road network used for calculations, which may differ from the requested origin if Origin was not directly on a road."

Requirement vs recorded values: the REQUIREMENT is that SnappedOrigin be the submitted Origin resolved onto the nearest routable road segment, emitted at full double precision and consistent with the returned Isolines geometry. The specific Seattle-area coordinates above are this one recording's values and are NOT part of the requirement. What is value-independent, and what shows the emulator does not snap: the two axes are off by magnitudes differing by roughly two orders of magnitude (7th decimal of longitude vs 5th decimal of latitude) and the longitude deviation is sub-centimetre — a displacement far too small to be a projection onto a road centreline, and consistent instead with a value computed from the request coordinate. Status 200, the member's presence, its arity and the rest of the response are correct; the divergence is confined to the two SnappedOrigin values.

## Steps to Reproduce
1. git_clone() the repo and let the emulator be built from that checkout.
2. Call replay_wire_corpus().
3. In the result find the cluster with divergence_key service=geo-routes|CalculateIsolines|status=200->200|keys=$.SnappedOrigin[0],$.SnappedOrigin[1] — fixture geo-routes-calculate-isolines-distance-threshold, step task#1.
4. Equivalently by hand: POST /v2/isolines with an Origin that is near but not exactly on a road segment and a distance threshold in Thresholds (TravelMode default), and read $.SnappedOrigin in the 200 response. The emulator returns a coordinate that differs from the submitted Origin only by a sub-snap perturbation (sub-centimetre in longitude), where AWS returns the point projected onto the nearest routable road segment.
5. Re-issue the same call with the Origin shifted by a few sub-centimetre increments: the emulator's SnappedOrigin shifts with it, instead of staying put on the same road segment — confirming the value is derived from the input rather than from the road network.
6. Check the returned Isolines geometry against the returned SnappedOrigin: the emulator's reported origin is not a vertex of / is not consistent with the polygon the isoline was grown from.
7. The fix is confirmed when SnappedOrigin is a genuinely road-snapped coordinate at full double precision (displaced from the submitted Origin by the actual snap distance, in both axes as the graph requires), the Isolines geometry is grown from that same point, and geo-routes-calculate-isolines-distance-threshold#task#1 replays clean.
