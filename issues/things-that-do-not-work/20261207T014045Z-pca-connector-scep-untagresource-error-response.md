Issue-Severity: LOW
Issue-Gap-Class: error-response
Issue-Commit: 16d01b303b70106aa8b64adf55a85b81d4ab68be

# The region-isolation census claims to cover every ARN-identifying operation but never calls UntagResource — the one tag-removing write

_Filed: 2026-12-07T01:40:45Z_
_Operation: UntagResource | Class: error-response_

> _Note: this issue was identified against the code base at commit `16d01b303b70106aa8b64adf55a85b81d4ab68be`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`tests/all/region_isolation.rs` is the suite that states and asserts this service's cross-Region rule, and both its module doc and the doc of its central test claim the table spans EVERY operation that identifies a resource by ARN, including the tagging calls, and that none of them changes anything.

The table does not hold `UntagResource`. The suite defines foreign-Region helpers for `CreateConnector`, `GetConnector`, `DeleteConnector`, `ListConnectors`, `CreateChallenge`, `GetChallengePassword`, `GetChallengeMetadata`, `DeleteChallenge`, `ListChallengeMetadata`, `ListTagsForResource` and `TagResource` — 11 of the service's 12 operations — and never issues a `DELETE /tags/{ResourceArn}`. The omitted operation is the only tagging call that REMOVES state, so it is precisely the one whose "and writes nothing" half is destructive: `UntagResource` reaches the store through `store.tag_write_refusal(&region, ..)` and `store.taggable_mut(&region, ..)`, and if either lost its Region filter the handler would drop another Region's tags with no test in this crate failing. (The handler is Region-correct today; what is missing is the row of the census that claims to hold it.)

Same omission inside the per-challenge loop: a challenge ARN of a foreign Region is read through `ListTagsForResource` there, but neither tagging WRITE is exercised against it.

## Evidence

The claim — services/service-com-amazonaws-pcaconnectorscep-pcaconnectorscep/tests/all/region_isolation.rs:9-17:
```
//! therefore neither lists nor resolves it: the listing omits it, and every operation that
//! identifies it by ARN answers as though it did not exist — a read with
//! `ResourceNotFoundException` (HTTP 404) ... a tagging call with the
//! tagging layer's
//! own not-found refusal, a delete with the accepted no-op its 202 output is — and writes
//! nothing.
```
and tests/all/region_isolation.rs:351-356:
```
/// Every operation that identifies a resource by ARN answers for the Region it is signed for
/// only: a read is 404, a tagging call is the tagging layer's own not-found refusal, a delete
/// is the accepted no-op — and none of them changes anything, so the owning Region still
/// serves the resource untouched.
#[tokio::test]
async fn every_operation_refuses_an_arn_of_another_region() {
```

The table under it — the only tagging calls made are the two at tests/all/region_isolation.rs:428-435:
```
        harness::assert_tagging_not_found(
            &list_tags(&router, foreign, &connector_arn).await,
            &format!("{case}: ListTagsForResource"),
        );
        harness::assert_tagging_not_found(
            &tag_resource(&router, foreign, &connector_arn, json!({ "owner": "foreign" })).await,
            &format!("{case}: TagResource"),
        );
```
and the suite's only tagging helpers are `list_tags` (line 207, `"GET"`) and `tag_resource` (line 211, `"POST"`). A grep of the file for `untag`/`Untag` returns nothing.

The uncovered write — services/service-com-amazonaws-pcaconnectorscep-pcaconnectorscep/src/ops/untag_resource.rs:219-227:
```
        let Some(mut target) = store.taggable_mut(&region, &resource_arn) else {
            return Err(not_found());
        };
        ...
        target.remove_tags(&input.tag_keys, now);
```
whose Region filter is the one at src/state.rs:677-693 (`taggable_mut` -> `connector_mut`, which refuses a foreign-Region ARN).

## Steps to Reproduce

1. Read the doc of `every_operation_refuses_an_arn_of_another_region` at tests/all/region_isolation.rs:351-355 — it claims every ARN-identifying operation, tagging calls included.
2. grep the file for `untag` / `"DELETE", &format!("/tags/` — there is no call: the tagging helpers are only `list_tags` (GET) at line 207 and `tag_resource` (POST) at line 211.
3. Create a connector in eu-west-2, tag it, then call `DELETE /tags/{arn}?tagKeys=owner` signed for us-east-1 — the behaviour the census claims to assert (tagging-layer not-found, tags untouched in eu-west-2) is never exercised by any test in this crate.
4. Delete the `arn_region(..) != Some(region)` guard in `ComAmazonawsPcaconnectorscepPcaconnectorscepState::connector_mut` (src/state.rs:611-613) and re-run the suite: the foreign-Region tag REMOVAL goes unnoticed because no row drives UntagResource.
