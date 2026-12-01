Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 0668fe9dcc0fc799ff397a2927fed2825b88c532

# An empty preferredResources/utilizationPreferences list silently deletes the stored preference the same handler treats as "no preference set"

_Filed: 2026-11-29T13:19:42Z_
_Operation: PutRecommendationPreferences | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `0668fe9dcc0fc799ff397a2927fed2825b88c532`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

The two list-valued preference members are read TWO different ways inside one handler call.

The admission half (`request_rejection`) treats an EMPTY list as "this request sets no preference": `is_set` for both `PreferredResources` and `UtilizationPreferences` is computed as `is_some_and(|resources| !resources.is_empty())`, so an empty list skips the per-preference resource-type restriction entirely, and the per-entry well-formedness loop iterates nothing. The crate's own test names exactly this spelling "a request that sets no preference".

The write half (`PreferenceRecord::apply`) treats the same empty list as a VALUE that replaces what is stored: `if let Some(resources) = &input.preferred_resources { self.preferred_resources = resources.clone(); }`. An empty list therefore CLEARS a stored preferred-resources (or utilization) preference, and when it was the only preference on the key the handler then removes the whole record (`if !record.holds_any_preference() { guard.preferences.remove(&key); }`).

So a request that this handler's validation — and the crate's own test — classify as setting nothing destroys stored state: the account's preferred-resource include/exclude lists disappear, which changes the recommendation options every later read reports (that preference narrows the options: see `admitted_options` in the EC2/ASG readers). Deleting a preference is what `DeleteRecommendationPreferences` is for, and that handler deletes only the names the request lists ("Per-name deletion: only the named preferences leave the record"); nothing in the Put path states that an empty list is a deletion request. Both halves cannot be right: either the empty list states a preference (and the skipped resource-type restriction is wrong) or it states none (and the clearing is wrong).

## Evidence

Admission reads an empty list as "not set" — services/service-com-amazonaws-computeoptimizer-computeoptimizerservice/src/ops/put_recommendation_preferences.rs:389-406:
```
        (
            "PreferredResources",
            input
                .preferred_resources
                .as_deref()
                .is_some_and(|resources| !resources.is_empty()),
...
        (
            "UtilizationPreferences",
            input
                .utilization_preferences
                .as_deref()
                .is_some_and(|preferences| !preferences.is_empty()),
```

The write reads the SAME empty list as a replacement value — src/state.rs:700-705:
```
        if let Some(preferences) = &input.utilization_preferences {
            self.utilization_preferences = preferences.clone();
        }
        if let Some(resources) = &input.preferred_resources {
            self.preferred_resources = resources.clone();
        }
```
under its own doc at src/state.rs:684-686: "Apply a `PutRecommendationPreferences` request: \"Creates a new recommendation preference or updates an existing recommendation preference\" — so a supplied field replaces the stored one and a field the request omits is left alone."

...and the cleared record is then dropped — src/ops/put_recommendation_preferences.rs:296-299:
```
        if !record.holds_any_preference() {
            guard.preferences.remove(&key);
            return Ok(PutRecommendationPreferencesOutput {});
        }
```

The crate's own test calls this spelling a request that sets no preference — tests/all/preference_records_hold_a_preference.rs:68-71 (inside `fn requests_that_set_no_preference()`):
```
        (
            "an empty preferredResources list",
            json!({"resourceType": "EcsService", "preferredResources": []}),
        ),
```
and tests/all/preference_records_hold_a_preference.rs:93-94: `async fn a_put_that_sets_no_preference_stores_no_record()` — which only covers the FRESH store, never a second call against a key that already holds the preference, so the clearing path is untested.

The documented deletion path is the other operation — src/ops/delete_recommendation_preferences.rs:223-225: "Per-name deletion: only the named preferences leave the record addressed by (resourceType, scope); every other preference on it survives".

## Steps to Reproduce

1. POST UpdateEnrollmentStatus {"status":"Active","includeMemberAccounts":false} -> 200
2. POST PutRecommendationPreferences {"resourceType":"Ec2Instance","scope":{"name":"AccountId","value":"<this account>"},"preferredResources":[{"name":"Ec2InstanceTypes","includeList":["m5.large"]}]} -> 200
3. POST GetRecommendationPreferences {"resourceType":"Ec2Instance","scope":{"name":"AccountId","value":"<this account>"}} -> one detail carrying the preferredResources include list
4. POST PutRecommendationPreferences {"resourceType":"Ec2Instance","scope":{"name":"AccountId","value":"<this account>"},"preferredResources":[]} -> 200 (the handler's own validation classified this request as setting no preference)
5. POST GetRecommendationPreferences {"resourceType":"Ec2Instance","scope":{"name":"AccountId","value":"<this account>"}} -> actual: the record is gone (empty recommendationPreferencesDetails); the stored preference was deleted by a request no name was supplied for, while DeleteRecommendationPreferences is the per-name deletion path
6. Same with {"resourceType":"Ec2Instance","utilizationPreferences":[]} against a key holding a stored utilizationPreferences preference
