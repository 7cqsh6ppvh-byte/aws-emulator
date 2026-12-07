Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: e71db81bff402508519195951f45356aa3ed3d97

# A functionName taken in one Region blocks the create in every other Region, although the crate states the Regions partition the store

_Filed: 2026-12-07T09:23:12Z_
_Operation: CreateWebFunction | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `e71db81bff402508519195951f45356aa3ed3d97`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

The web-function store is keyed by `functionName` alone, with no Region in the key, while the crate states that a web function is a REGIONAL resource and that "the Regions' views partition the store between them". The two cannot both hold, and `CreateWebFunction` is where the contradiction becomes a hard failure: `refuse_if_taken` looks the requested name up in the whole map, so a create signed for eu-west-1 is refused 409 ConflictException ("A web function named <name> already exists.") because some OTHER Region holds a function of that name — a resource the refusing Region's own reader (`ListWebFunctions`, which walks `functions_in_region`) reports nothing about and whose count `GetWebAccountSettings` reports as 0 for that Region. The same global key space also lets the readers cross the partition in the other direction: `GetWebFunction` (and every sibling that calls `resolve_function_name` then `state.functions.get(..)`) answers 200 for a function whose stored ARN names a different Region than the call was signed for, so one Region's reader reports a function that Region's listing denies holding. Same root cause, same line of state: the identity the store enforces is the bare name, not (Region, name).

Note this is the remaining half of two already-FIXED gaps that made `ListWebFunctions` and `accountUsage.functionCount` Region-scoped: the writes and the single-resource reads were left walking the whole map.

## Evidence

The stated invariant, src/state.rs:569-573 (doc of `functions_in_region`):
```
/// A record is read against [`DEFAULT_REGION`] rather than against the Region
/// the asking call was signed for, so each stored function belongs to exactly
/// ONE Region — the one its ARN names, ... and the Regions' views partition the store between them.
```
The key space that contradicts it, src/state.rs:523-526:
```
/// Every stored web function, keyed by `functionName` — the resource's
/// identity in this API. ...
pub functions: BTreeMap<String, WebFunction>,
```
The create's refusal, src/ops/create_web_function.rs:160-178 — no Region anywhere in it:
```
fn refuse_if_taken(
    state: &crate::state::ComAmazonawsLambdawebLambdawebState,
    function_name: &str,
) -> Result<(), CreateWebFunctionError> {
    let Some(existing) = state.functions.get(function_name) else {
        return Ok(());
    };
    Err(... ConflictException { message: format!("A web function named {} already exists.", existing.function_name), ...
```
(the same handler's quota check, create_web_function.rs:185, likewise counts `state.functions.len()` over every Region — one cause, two symptoms.)

The sibling that DOES apply the Region view, src/ops/list_web_functions.rs:157-162 and 191-193:
```
// A web function is a REGIONAL resource — it belongs to the Region its own
// stored ARN names — so this listing reports the account's functions in the
// Region the call was signed for ...
let matching: Vec<&crate::state::WebFunction> = state
    .functions_in_region(&region)
```
The reader that skips it, src/ops/get_web_function.rs:185-186:
```
let name = crate::state::resolve_function_name(&input.function_name);
let Some(function) = state.functions.get(name) else {
```
Test coverage: tests/all/list_web_functions_region_scope.rs pins the Region partition for the LISTING only, and its table deliberately avoids the collision — "The names deliberately INTERLEAVE in `functionName` order across Regions" (line 31), every name unique across the `PLACEMENTS` rows (lines 35-41) — so no existing test pins a same-named create in two Regions or a cross-Region `GetWebFunction`.

## Steps to Reproduce

1. Sign `PUT /2025-03-07/web-functions` for us-east-1 with body {"functionName": "demo"} — 202, `functionArn` = arn:aws:lambda:us-east-1:<account>:web-function/demo.
2. Sign the same `PUT /2025-03-07/web-functions` for eu-west-1 with body {"functionName": "demo"} — expected: a second, eu-west-1 function (the Regions partition the store); actual: 409 ConflictException "A web function named demo already exists." from refuse_if_taken (create_web_function.rs:164).
3. Sign `POST /2025-03-07/web-functions` (ListWebFunctions) for eu-west-1 — `functions` is empty, so the create above was refused on behalf of a resource that Region reports it does not hold; `GET /2025-03-07/web-account-settings` for eu-west-1 reports accountUsage.functionCount 0.
4. Sign `GET /2025-03-07/web-functions/demo` for eu-west-1 — 200 with `functionArn` naming us-east-1, i.e. the single-resource read crosses the partition its own Region's listing enforces.
