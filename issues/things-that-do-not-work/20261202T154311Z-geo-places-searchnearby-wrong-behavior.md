Issue-Severity: LOW
Issue-Gap-Class: wrong-behavior
Issue-Commit: 4649316e4b0e48d06c6eaa59fb4cdb726c6a9484

# FoodTypes are reported with a derived Id that Include/ExcludeFoodTypes cannot match

_Filed: 2026-12-02T15:43:11Z_
_Operation: SearchNearby | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `4649316e4b0e48d06c6eaa59fb4cdb726c6a9484`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`PlaceRecord::food_types_modeled` hands out each food type with a DERIVED id (`normalize_tokens(name).join("_")`), but `PlaceRecord::has_food_type` — the predicate behind SearchNearby's `Filter.IncludeFoodTypes` / `Filter.ExcludeFoodTypes` — compares the requested value only against the stored NAME. So a client that feeds back the `FoodType.Id` it was just handed filters on a token the crate never compares against: `IncludeFoodTypes` keeps nothing and `ExcludeFoodTypes` excludes nothing, silently, with a 200.

This contradicts both siblings of the same family in the same module: `has_category` deliberately matches "by id or by name", and `business_chains_modeled` carries a comment stating the rule this food-type path breaks — that an id handed out must stay comparable to what the catalog holds because the filter compares ids as strings.

With today's seed catalog every food type is a single word (`"American"`, `"Coffee"`, `"French"`), so the derived id differs from the name only by case and `eq_ignore_ascii_case` still matches; the divergence is therefore latent rather than visible — hence LOW — but the id-minting rule the crate states for business chains is already broken, and the first multi-word food type added to the catalog ("Deep Dish Pizza" -> id "deep_dish_pizza") turns it into a wrong answer.

## Evidence

Side A — the id handed out, `services/service-com-amazonaws-geoplaces-placesservice/src/state.rs:1886-1900`:
```
    pub fn food_types_modeled(&self) -> Option<Vec<FoodType>> {
        ...
                .map(|name| FoodType {
                    localized_name: name.clone(),
                    id: Some(normalize_tokens(name).join("_")),
```
Side B — what the filter compares, `src/state.rs:2165-2172`:
```
    /// Does this place offer one of the named food types?
    pub fn has_food_type(&self, food_types: &[String]) -> bool {
        food_types.iter().any(|wanted| {
            self.food_types
                .iter()
                .any(|food_type| wanted.eq_ignore_ascii_case(food_type))
```
The sibling predicate accepts either form, `src/state.rs:2155-2163`:
```
    /// Does this place carry one of the named categories (by id or by name)?
    pub fn has_category(&self, categories: &[String]) -> bool {
        ... wanted.eq_ignore_ascii_case(&category.id) || wanted.eq_ignore_ascii_case(&category.name)
```
The rule the crate states for the same hazard, `src/state.rs:1908-1910`:
```
        // The `Id` is the chain identifier AS STORED. Case-folding it would hand
        // out an id that no longer compares equal to the one the catalog holds,
        // and chain filtering compares ids as strings.
```
Caller: `src/ops/search_nearby.rs:277-288` applies `has_food_type` for both `include_food_types` and `exclude_food_types`.
Seed data making the divergence latent today: `src/state.rs:3985` `.with_food_types(&["American"])`, `src/state.rs:4579` `.with_food_types(&["Coffee", "French"])`.
Test coverage: a grep for `food_type|FoodTypes` over `tests/` returns no match, so neither the reported `Id` nor the food-type filter is pinned by a test.

## Steps to Reproduce

1. POST /v2/search-nearby with a QueryPosition near a seeded restaurant and AdditionalFeatures left unset; note a result item's FoodTypes entry and its Id (e.g. name "Coffee", Id "coffee")
2. Add a multi-word food type to a seeded record (or observe the code path): `food_types_modeled` mints Id "deep_dish_pizza" for the name "Deep Dish Pizza" (src/state.rs:1895)
3. POST /v2/search-nearby with Filter.IncludeFoodTypes set to that reported Id — `has_food_type` (src/state.rs:2166-2172) compares it only against the stored name, so the filter keeps nothing and the response is a 200 with an empty ResultItems, while the same request using Filter.IncludeCategories with a reported category Id works (src/state.rs:2156-2163)
