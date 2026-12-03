Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: fda28f3dd3639e3dff21cc0d82d353c2b43db885

# ParsedQuery reports QueryComponent "AddressNumber", 13 characters, breaking the modeled @length 0..11

_Filed: 2026-12-03T22:05:42Z_
_Operation: Geocode | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `fda28f3dd3639e3dff21cc0d82d353c2b43db885`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

For a structured Geocode query, `explain_match` echoes each supplied `QueryComponents` member as a parsed component whose `QueryComponent` is the MEMBER NAME, and `parsed_query` puts it straight into the response. The model constrains `ParsedQueryComponent$QueryComponent` to `@length(min: 0, max: 11)`. Of the eight member names the handler can emit, `"AddressNumber"` is 13 characters, so any Geocode request that supplies `QueryComponents.AddressNumber` and matches a record answers with a `ParsedQuery.Address.AddressNumber[*].QueryComponent` value outside the declared length — an out-of-contract response body that a constraint-checking client (or output validation) rejects. Every other emitted value is inside the bound (`"Query"` 5, `"PostalCode"` 10, `"SubRegion"` 9), so the defect is isolated to this one component, which is exactly why it is easy to miss: the crate's own test for this path only asserts Country/Region/Locality.

## Evidence

Model — `smithy_query(query="shape", shape="ParsedQueryComponent")`:
```
"QueryComponent": {"target": "SensitiveString", "length": {"min": 0, "max": 11}, "sensitive": true,
  "doc": "<p>The address component that the parsed query component corresponds to.</p>"}
```

The value emitted — services/service-com-amazonaws-geoplaces-placesservice/src/state.rs:2136-2147:
```
        for (component, value) in components {
            let Some(score) = self.address.component_affinity(component, value) else {
                continue;
            };
            explanation.components.push(ComponentMatch {
                component,
                score,
                start_index: 0,
                end_index: value.chars().count() as i32,
                value: value.clone(),
                query_component: (*component).to_string(),
            });
```
where `component` comes from the handler's supplied-component list, which includes the 13-character name — src/ops/geocode.rs:421-430:
```
        ("Street", components.street.as_ref()),
        ("AddressNumber", components.address_number.as_ref()),
        ("PostalCode", components.postal_code.as_ref()),
```
(and `crate::state::ADDRESS_COMPONENTS`, state.rs:97-106, ends with `"AddressNumber"`).

It reaches the wire — src/ops/geocode.rs:472-493:
```
    let spans = |component: &str| {
        explanation.spans_of(component).map(|spans| {
            spans
                .into_iter()
                .map(|matched| ParsedQueryComponent {
                    ...
                    query_component: Some(matched.query_component.clone()),
...
        address_number: spans("AddressNumber"),
```

Test coverage: `tests/all/result_item_composition.rs:500-512` pins `QueryComponent` to the member name only for `("Country", "USA"), ("Region", "Washington"), ("Locality", "Seattle")` — all ≤ 11 characters — so no test pins the 13-character value, and no comment in the crate justifies exceeding the modeled length. The request that triggers it is already exercised: `tests/all/places_catalog.rs:384` posts `json!({"QueryComponents": {"Locality": "Seattle", "AddressNumber": "400"}})` and `tests/all/result_item_composition.rs:640` posts `json!({"Locality": "Seattle", "Street": "Broad St", "AddressNumber": "400"}})`, neither of which inspects `QueryComponent`.

## Steps to Reproduce

1. POST /v2/geocode with {"QueryComponents": {"Locality": "Seattle", "AddressNumber": "400"}} (the body tests/all/places_catalog.rs:384 already sends).
2. Read `ResultItems[0].ParsedQuery.Address.AddressNumber[0].QueryComponent` in the 200 response: it is the string "AddressNumber", 13 characters.
3. Compare with `ParsedQueryComponent$QueryComponent`, modeled `@length(min: 0, max: 11)` — the response carries a value two characters past the declared maximum.
