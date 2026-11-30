Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: f104537a1aab27d6beff8f7f179845ff627d34ba

# A record written with an empty `scope` object is reported back carrying that object, although the crate states it names no scope level

_Filed: 2026-11-29T21:55:39Z_
_Operation: GetRecommendationPreferences | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `f104537a1aab27d6beff8f7f179845ff627d34ba`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

This crate states ONE rule for the two spellings of "no scope": a request that omits `scope` and a request that sends a `Scope` object with neither member set name the same scope level (none) and address the same stored record. `GetRecommendationPreferences` applies that rule on the way IN — it narrows and fingerprints with `crate::state::selected_scope`, whose doc says a reader must use that value "never the member as it arrived" — but reports the record's scope on the way OUT exactly as it arrived.

`PutRecommendationPreferences` stores the raw member (`PreferenceRecord::for_key(&input.resource_type, input.scope.as_ref())` -> `scope: scope.cloned()`), so a record written with `"scope": {}` keeps `Some(Scope { name: None, value: None })` while its key is the account-default key `(resource_type, None, None)` — the very same key a write with no `scope` at all addresses. `PreferenceRecord::to_detail()` then hands that stored value straight to `RecommendationPreferencesDetail$scope`.

So one and the same account-default record is reported two different ways depending only on which spelling the FIRST write happened to use: `"scope": {}` for a record created by a request that sent the empty object, and no `scope` member at all for a record created by a request that omitted it. A later write with the other spelling updates that same record (`record.apply(&input)` never touches `scope`) and does not correct the echo, so the difference is permanent. A client reading the response is told the preference has a scope object where the crate's own rule says there is no scope level.

## Evidence

The rule, stated twice in the state module.

`services/.../src/state.rs:631-639` (`PreferenceKey::new`):
```
    /// The key `resource_type` + `scope` addresses. An empty `Scope` object (neither
    /// member set) addresses the same record as no scope at all.
    pub fn new(resource_type: &str, scope: Option<&Scope>) -> Self {
        Self {
            resource_type: resource_type.to_string(),
            scope_name: scope.and_then(|s| s.name.clone()),
            scope_value: scope.and_then(|s| s.value.clone()),
        }
    }
```

`services/.../src/state.rs:642-651` (`selected_scope`):
```
/// The scope a request SELECTS by: `None` both for a request that supplies no scope and for
/// one carrying a `Scope` object with neither member set, which names no scope level and
/// addresses the same record as no scope at all ([`PreferenceKey::new`]).
///
/// The two spellings are therefore ONE selection, so a reader narrows its answer with this
/// value and digests this value into its page token's [`fingerprint`] — never the member as
/// it arrived — the same rule [`selected_list`] states for an optional list.
pub fn selected_scope(scope: Option<&Scope>) -> Option<&Scope> {
    scope.filter(|scope| scope.name.is_some() || scope.value.is_some())
}
```

The reader honours it for SELECTION — `services/.../src/ops/get_recommendation_preferences.rs:203-207`:
```
        // The scope this request selects by: a `Scope` object carrying neither member names
        // no scope level and addresses the same record as no scope at all, so it narrows
        // nothing, exactly as a scope the request leaves out does
        // ([`crate::state::selected_scope`]).
        let scope = crate::state::selected_scope(input.scope.as_ref());
```
...and breaks it for REPORTING — `services/.../src/ops/get_recommendation_preferences.rs:279-282`:
```
        let details: Vec<RecommendationPreferencesDetail> = page
            .iter()
            .map(|(_, record)| record.to_detail())
            .collect();
```

What `to_detail` reports — `services/.../src/state.rs:743-746`:
```
    pub fn to_detail(&self) -> RecommendationPreferencesDetail {
        RecommendationPreferencesDetail {
            scope: self.scope.clone(),
            resource_type: Some(self.resource_type.clone()),
```

Where that un-normalised value comes from — `services/.../src/state.rs:679-685`:
```
    pub fn for_key(resource_type: &str, scope: Option<&Scope>) -> Self {
        Self {
            scope: scope.cloned(),
            resource_type: resource_type.to_string(),
            ..Self::default()
        }
    }
```
called with the RAW member — `services/.../src/ops/put_recommendation_preferences.rs:282-290`:
```
        let key = crate::state::PreferenceKey::new(&input.resource_type, input.scope.as_ref());
        // The record this request leaves at that key: whatever the key already holds, or a
        // record for a key it does not, with the supplied fields merged into it. Computed
        // before anything is stored, so what is stored is decided by what the merge
        // actually holds.
        let mut record = guard.preferences.get(&key).cloned().unwrap_or_else(|| {
            crate::state::PreferenceRecord::for_key(&input.resource_type, input.scope.as_ref())
        });
        record.apply(&input);
```
(`record.apply` never assigns `scope` — `src/state.rs:690-712` only touches the preference fields — so the first spelling sticks.)

Test coverage: `tests/all/preference_records_hold_a_preference.rs:35-38` is the only place in the suite that sends `"scope": {}`:
```
        (
            "an empty scope object",
            json!({"resourceType": "LambdaFunction", "scope": {}}),
        ),
```
and it is in `requests_that_set_no_preference()`, i.e. every one of those requests stores NO record at all (`tests/all/preference_records_hold_a_preference.rs:32`), so the echoed-scope case is never exercised. `tests/all/enrollment_and_preferences.rs` exercises the preference read with named scopes only.

## Steps to Reproduce

1. UpdateEnrollmentStatus(status="Active") so the preference operations are admitted.
2. PutRecommendationPreferences with body {"resourceType":"Ec2Instance","scope":{},"enhancedInfrastructureMetrics":"Active"} — accepted 200, stored at the account-default key (resourceType=Ec2Instance, scope_name=None, scope_value=None).
3. GetRecommendationPreferences with body {"resourceType":"Ec2Instance"} — observe the one detail reported carries "scope": {} , a Scope object naming no scope level.
4. Repeat steps 1-3 in a fresh emulator but omit `scope` from the Put body — the same account-default record is now reported with no `scope` member at all.
5. Both records are the same record by state.rs:631-632 ("An empty `Scope` object (neither member set) addresses the same record as no scope at all") and by state.rs:649-651, yet the two reads differ; a follow-up Put with the other spelling does not change the echo, because `PreferenceRecord::apply` never reassigns `scope`.
