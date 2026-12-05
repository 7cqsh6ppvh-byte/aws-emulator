Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 9173d9465dacc78a9557cff0d0af1671207b7e0b

# Every reported FoodType is marked Primary: true, so a place offering two food types reports two primary ones

_Filed: 2026-12-03T09:39:47Z_
_Operation: GetPlace | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `9173d9465dacc78a9557cff0d0af1671207b7e0b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`PlaceRecord::food_types_modeled` — the ONE helper every operation that reports `FoodTypes` calls (GetPlace, Geocode, ReverseGeocode, SearchNearby, SearchText, Suggest) — hardcodes `primary: Some(true)` on every entry of the list. `FoodType$Primary` is modelled as the flag that singles out THE primary food type among several (the model's own example is a place that serves both fast food and dessert, where fast food is the primary one), so a place that offers more than one food type must report at most one entry with `Primary: true`. Two seeded catalog records do offer two food types each ("Founding Farmers" — American + Farm to Table; "Cafe de Flore" — Coffee + French), so a GetPlace (or Geocode/SearchText/SearchNearby/Suggest) response for either of them states that BOTH of its food types are the primary one, which is self-contradictory and tells a client nothing it can rank on.

This is also inconsistent with the two sibling projections in the very same `impl PlaceRecord` block, which both implement "exactly one of these is the primary": `categories_modeled` reports the per-category flag the seed builder sets only on the FIRST category (`with_categories`: "Categories, the first of which is the place's primary one", `primary: rank == 0`), and `access_points_modeled` reports `primary: Some(rank == 0)`. Only the food-type projection skips that rule — the seed builder `with_food_types` keeps no rank at all, so the information needed to mark one of them is thrown away at seed time.

GetPlace is named here because it is the operation whose documented output member `FoodTypes` this helper fills in full; the same helper and the same wrong value serve the five other operations listed above.

## Evidence

Smithy, `smithy_query(query="shape",shape="FoodType")` — `Primary`: "Boolean which indicates if this food type is the primary offered by the place. For example, if a location serves fast food, but also dessert, he primary would likely be fast food."

The handler path: services/service-com-amazonaws-geoplaces-placesservice/src/ops/get_place.rs:305 `food_types: place.food_types_modeled(),` (same call at geocode.rs:387, reverse_geocode.rs:291, search_nearby.rs:378, search_text.rs:562, suggest.rs:403).

The helper marks EVERY entry primary — src/state.rs:1897-1912:
```
    /// `FoodTypes`, or `None` when this place has none (modeled `len 1..100`).
    pub fn food_types_modeled(&self) -> Option<Vec<FoodType>> {
        ...
                .map(|name| FoodType {
                    localized_name: name.clone(),
                    id: Some(food_type_id(name)),
                    primary: Some(true),
                })
```
(`primary: Some(true)` is src/state.rs:1908.)

The two sibling projections in the SAME impl block implement the single-primary rule — src/state.rs:1887-1891:
```
                .map(|category| Category {
                    id: category.id.clone(),
                    name: category.name.clone(),
                    localized_name: Some(category.name.clone()),
                    primary: Some(category.primary),
```
and src/state.rs:1988-1991:
```
                .map(|(rank, point)| AccessPoint {
                    position: Some(coordinate_pair(*point).to_vec()),
                    r#type: None,
                    primary: Some(rank == 0),
```
with the rule stated on the seed builder — src/state.rs:1629-1637:
```
    /// Categories, the first of which is the place's primary one.
    fn with_categories(mut self, categories: &[(&str, &str)]) -> Self {
        ...
                primary: rank == 0,
```
while the food-type builder keeps no rank — src/state.rs:1643-1646:
```
    fn with_food_types(mut self, food_types: &[&str]) -> Self {
        self.food_types = food_types.iter().map(|name| (*name).to_string()).collect();
        self
    }
```

Seeded records with TWO food types — src/state.rs:4007 `.with_food_types(&["American", "Farm to Table"])` (record "Founding Farmers", src/state.rs:3993) and src/state.rs:4601 `.with_food_types(&["Coffee", "French"])` (record "Cafe de Flore", src/state.rs:4589).

Test coverage: `tests/all/food_type_filters.rs` is the only food-type suite and it reads each entry as `(LocalizedName, Id)` only (tests/all/food_type_filters.rs:79-88, `a_reported_food_type_id_is_the_token_form_of_its_reported_name` at :126); grepping the whole `tests/` tree for `[Pp]rimary` returns no matches, so nothing in the crate pins the current value.

## Steps to Reproduce

1. POST /v2/search-text with {"QueryText": "Founding Farmers", "BiasPosition": [-77.044230, 38.900800]} and take the returned PlaceId.
2. GET /v2/place/{PlaceId}
3. Observe `FoodTypes` is [{"LocalizedName": "American", "Id": "american", "Primary": true}, {"LocalizedName": "Farm to Table", "Id": "farm_to_table", "Primary": true}] — both entries claim to be the primary food type the place offers.
4. Compare the same response's `Categories` for "Cafe de Flore" (two categories: Coffee Shop, Restaurant), where exactly one entry carries "Primary": true, and its `AccessPoints`, where only the first is primary.
