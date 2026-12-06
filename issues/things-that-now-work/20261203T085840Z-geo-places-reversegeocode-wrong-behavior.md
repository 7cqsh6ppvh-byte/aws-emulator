Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 3b5c9e7a0b593fd79078a64a9cb301a9ff1f9423

# QueryRadius drops places that cover the queried position even though they report Distance 0

_Filed: 2026-12-03T08:58:40Z_
_Operation: ReverseGeocode | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `3b5c9e7a0b593fd79078a64a9cb301a9ff1f9423`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

ReverseGeocode selects its candidates through `crate::state::ComAmazonawsGeoplacesPlacesserviceState::at_position`. That function computes and REPORTS a result's `Distance` as the distance to the AREA the result covers (0 whenever the place's `MapView` encloses the queried point), but when the caller supplies a `QueryRadius` it SELECTS candidates with `nearby()`, which filters on the great-circle distance to the record's own centre point. The two metrics are different, so a place that covers the queried position — whose reported `Distance` is 0 and therefore inside every radius — is silently dropped unless its centre happens to be within the radius.

Observable effect: a reverse geocode of a city-centre position with no radius returns the enclosing Locality, SubRegion, Region and Country records, each at `Distance: 0`; the same request with `QueryRadius: 50` returns none of them, although every one of them would have been reported at a distance of 0 <= 50. The radius therefore removes results that are, by this module's own definition of `Distance`, zero metres from the query, and the response can never be reconciled with the `Distance` values it carries.

The filter and the reported value should use the same notion of distance: the radius bound should be applied to the distance the result reports (0 for a covering place), not to the centre distance that is then overwritten.

## Evidence

The reported metric, state.rs:3488-3495 (doc on `at_position`):
"Either way the `Distance` a candidate carries is its distance from the queried position to the AREA the result covers, not to the record's own centre: a place whose `MapView` — \"the bounding box enclosing the geometric shape (area or line) that an individual result covers\" — contains the point is AT the point, zero metres away, because the point is inside it. A record that does not cover the position keeps its great-circle distance, so a `Distance` of zero and a result covering the queried position mean each other."

The selecting metric, state.rs:3496-3498:
```
pub fn at_position(&self, position: [f64; 2], radius: Option<i64>) -> Vec<Scored> {
    let candidates = match radius {
        Some(_) => self.nearby(position, radius),
```
and state.rs:3452-3458 (`nearby`):
```
.map(|(index, place)| Scored { index, score: 1.0, name_score: 0.0,
    distance: distance_metres(position, place.position),
})
.filter(|candidate| radius.is_none_or(|radius| candidate.distance <= radius))
```
`place.position` is the record's centre, so the covering test is never consulted; the covering test is applied only afterwards, to OVERWRITE the distance of whatever survived — state.rs:3520-3524:
```
let covers = place.covers(position);
let own = candidate.distance;
( Scored { distance: if covers { 0 } else { own }, ..candidate },
```

The handler states the rule the code breaks, src/ops/reverse_geocode.rs:236-239:
```
// With a radius, every place within it; without one, the places that
// COVER the queried position — resolving a position answers out of the
// places at that point, and out of nothing else.
let mut candidates = state.at_position(query_position, input.query_radius);
```
A covering place is 0 m away by the reported metric, i.e. "within" any radius, yet it is not returned.

The crate's own test states the same rule, tests/all/reverse_geocode_positions.rs:206-209:
"`Distance` zero and a result covering the queried position mean each other: a result is zero metres away exactly when its own `MapView` encloses the point, and a result that does not cover the point is reported only inside the `QueryRadius` the caller allowed, at its real distance."
The test only asserts `distance(&item) <= radius` for the items that come back (line 255-262) and never asserts that the covering places are still present when a radius is given, so the gap is not covered by it.

## Steps to Reproduce

1. POST /v2/reverse-geocode with {"QueryPosition": [-122.3493, 47.6205], "MaxResults": 100} (the Space Needle position, no QueryRadius) and note the result items: the enclosing Locality/SubRegion/Region/Country records are returned, each with "Distance": 0.
2. POST /v2/reverse-geocode with the same QueryPosition and MaxResults plus {"QueryRadius": 50}.
3. Observe that the records that reported Distance 0 in step 1 are missing, even though 0 <= 50: `nearby()` excluded them on their centre distance before `at_position` would have reported their distance as 0.
