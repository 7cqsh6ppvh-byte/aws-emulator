Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 106aa382fa1749b8cbcd627a4d42538a3294a5e0

# UntagResource counts repeated TagKeys entries against the per-rule tag bound, refusing a request that names one removable key

_Filed: 2026-12-02T18:56:03Z_
_Operation: UntagResource | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `106aa382fa1749b8cbcd627a4d42538a3294a5e0`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`UntagResource` applies the per-rule tag bound to the RAW LENGTH of the `TagKeys` list (`input.tag_keys.len()`), not to the number of distinct keys the request names. `TagKeys` carries no modelled length (OPERATIONS.md: `TagKeys` (list<string>, @httpQuery(tagKeys), required)) and is a query-string list, so repeats reach the handler verbatim. A request that names ONE key 51 times is therefore refused 400 `LimitExceededException` ("A notification rule holds at most 50 tags") even though it names a single key every rule can hold, and the tag it asked to remove stays on the rule.

The handler's own comment states the premise that makes the bound correct — "a request naming more keys than that names keys no rule can hold" — which is false for a request whose entries repeat. The crate's other reader of the very same member deliberately collapses repeats, and the sibling path that supplies keys counts distinct keys because `Tags` is a map, so this is the one place in the crate where the multiplicity of the request's own list changes the answer.

The fix is to count distinct keys; no response text and no existing test changes for any non-repeating request.

## Evidence

The bound, on the raw list — services/service-com-amazonaws-codestarnotifications-codestarnotifications-20191015/src/ops/untag_resource.rs:190-195:
```
        // The bound precedes the work: a rule holds at most `MAX_TAGS_PER_RULE` tags, so a
        // request naming more keys than that names keys no rule can hold, and it is
        // refused before anything is walked.
        if input.tag_keys.len() > st::MAX_TAGS_PER_RULE {
            return Err(over_tag_limit());
        }
```
The other side of the inconsistency, on the SAME member two lines further down — src/state.rs:1037-1052 (`reserved_tag_key_refusal`, the helper untag_resource.rs:203-204 calls with `input.tag_keys`):
```
/// The keys the refusal lists are the submitted ones
/// that carry [`RESERVED_TAG_KEY_PREFIX`], as submitted, in key order and without
/// repeats, so the text does not depend on the order or the multiplicity the request
/// happened to name them in.
pub fn reserved_tag_key_refusal<'a>(keys: impl IntoIterator<Item = &'a str>) -> Option<String> {
    let reserved: BTreeSet<&str> = keys
```
The sibling path's bound, which counts DISTINCT keys because the member is a map — src/ops/tag_resource.rs:189-191:
```
        // The bound precedes the work: a request naming more tags than one rule may hold
        // can never succeed, so it is refused before anything is built from it.
        if input.tags.len() > st::MAX_TAGS_PER_RULE {
```
(`input.tags` is the wire `HashMap<String, String>` handed to `st::rule_tags_from(Some(&input.tags))`, src/state.rs:1068-1070, so duplicate keys collapse before the count.)

Test coverage: the bound is exercised only with DISTINCT keys — tests/all/list_tags_for_resource.rs:525-567 (`let max = codestar::state::MAX_TAGS_PER_RULE;` … rows of `max-1`/`max`/`max+1` distinct keys, asserting "LimitExceededException") and tests/all/tag_resource.rs:572-634 (same shape, `format!("key-{index}")`). No test names a repeated key, so nothing pins the current behaviour.

## Steps to Reproduce

1. POST /createNotificationRule {"Name":"untag-dupes","Resource":"arn:aws:codecommit:us-east-1:123456789012:MyRepo","DetailType":"BASIC","EventTypeIds":["codecommit-repository-comments-on-commits"],"Targets":[]} -> 200 with an Arn
2. POST /tagResource {"Arn":"<arn>","Tags":{"team":"dev"}} -> 200, the rule holds one tag
3. POST /untagResource/<url-encoded arn>?tagKeys=team&tagKeys=team&... with the single key "team" repeated 51 times -> expected the key to be removed (200); actual 400 LimitExceededException "A notification rule holds at most 50 tags"
4. POST /listTagsForResource {"Arn":"<arn>"} -> the tag "team" is still there
5. Contrast with the sibling path: POST /tagResource with a JSON object that names "team" 51 times collapses to one key and answers 200, so the two tagging paths disagree on what "naming more keys than a rule can hold" means
