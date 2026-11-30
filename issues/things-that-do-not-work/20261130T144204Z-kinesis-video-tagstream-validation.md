Issue-Severity: MEDIUM
Issue-Gap-Class: validation
Issue-Commit: fc7b0a7201f9988ef13f9761b30b50d691c2d49d

# TagKey/TagValue @pattern is never enforced on the tag MAP, so TagStream stores a key the same crate refuses to accept back

_Filed: 2026-11-30T14:42:04Z_
_Operation: TagStream | Class: validation_

> _Note: this issue was identified against the code base at commit `fc7b0a7201f9988ef13f9761b30b50d691c2d49d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`ResourceTags` — the map `TagStreamInput$Tags` (and `CreateStreamInput$Tags`) target — constrains its key by `TagKey`'s `@pattern` `^([\p{L}\p{Z}\p{N}_.:/=+\-@]*)$` and its value by `TagValue`'s `@pattern` `^[\p{L}\p{Z}\p{N}_.:/=+\-@]*$`. The crate documents in `state.rs` that the framework's validating walk does NOT reach either side of a map — which is the whole reason `tag_key_violation`/`tag_value_violation` exist and re-check `@length` there — but those two helpers check length ONLY, and the key helper's own doc admits the pattern is left out. So `POST /tagStream {"StreamName": "s", "Tags": {"bad!key": "v"}}` is answered 200 and the illegal key is persisted and reported back by `ListTagsForStream` as a `TagKey` the model's own pattern rejects.

The gap is not merely unenforced, it is internally contradicted twice:

1. `untag_stream.rs` states the rule the tagging surface is supposed to hold — "a list member's `@length` and `@pattern` are checked by the request walk, and the same rule is applied here so both tagging operations refuse the same keys". That is false for `@pattern`: the same key string is a LIST member in `UntagStreamInput$TagKeyList`, where the walk does check `@pattern`, so a key `TagStream` accepted cannot be handed to `UntagStream` at all — the tag can be SET but not REMOVED, and nothing else in the crate can delete a single tag key.
2. `state.rs` assigns the fix to "that walk rather than ... one service's handlers", but the walk is precisely the thing the same doc comment says never reaches a map key, so no walk fix can reach this member; the handler is the only place that reads it.

`tag_value_violation` has the same hole on the value side (no pattern check at all), and `CreateStream` reaches the identical map, so the illegal key can also be planted at create time.

## Evidence

Model, `smithy_query(query="shape", shape="ResourceTags")`:
```
"ResourceTags": {"type": "map", "length": {"min": 1, "max": 50},
  "key": {"target": "TagKey", "length": {"min": 1, "max": 128}, "pattern": "^([\\p{L}\\p{Z}\\p{N}_.:/=+\\-@]*)$"},
  "value": {"target": "TagValue", "length": {"min": 0, "max": 256}, "pattern": "^[\\p{L}\\p{Z}\\p{N}_.:/=+\\-@]*$"}}
```

The crate states the walk does not reach a map key, which is why the handler checks it — src/state.rs:437-445:
```
/// A MAP KEY's own `@length` is not among the constraints the request walk's validator
/// checks — an empty key reaches the handler — so the operations that accept tag keys
/// enforce it themselves. ...
/// `TagKey`'s `@pattern` (`^([\p{L}\p{Z}\p{N}_.:/=+\-@]*)$`, a regular expression over
/// Unicode general categories) is NOT evaluated here: `@pattern` checking belongs to
/// the framework's validating walk, which owns it for every member it does reach, and
/// a key the pattern rejects is therefore stored rather than refused. Closing that gap
/// belongs in that walk rather than in one service's handlers.
```
and the helper that only checks length — src/state.rs:446-456:
```
pub fn tag_key_violation(member: &str, key: &str) -> Option<String> {
    let length = key.chars().count();
    if !(MIN_TAG_KEY_LENGTH..=MAX_TAG_KEY_LENGTH).contains(&length) {
```
with no pattern check on the value side either — src/state.rs:462-470 (`tag_value_violation` tests only `value.chars().count() > MAX_TAG_VALUE_LENGTH`).

The handler applies exactly those two helpers and nothing else — src/ops/tag_stream.rs:165-179:
```
        // Every key must be a `TagKey` and every value a `TagValue`; the request
        // walk checks neither side of a MAP, so the modelled bounds and character
        // classes are enforced before anything is written (see
        // `crate::state::tag_key_violation`).
        if let Some(violation) = input.tags.iter().find_map(|(key, value)| {
            crate::state::tag_key_violation("tags", key)
                .or_else(|| crate::state::tag_value_violation("tags", value))
        }) {
```
(the comment claims "character classes are enforced" — they are not).

The sibling comment that states the rule this breaks — src/ops/untag_stream.rs:157-160:
```
        // Every listed key must be a `TagKey`; a list member's `@length` and
        // `@pattern` are checked by the request walk, and the same rule is applied
        // here so both tagging operations refuse the same keys (see
        // `crate::state::tag_key_violation`).
```

That the walk does enforce `@pattern` for a member it reaches is pinned by this crate's own test — tests/all/boundary_refusal_wording.rs:304-314:
```
        Row {
            case: "a StreamARN that is not an ARN at all",
            path: "/listTagsForStream",
            request: serde_json::json!({ "StreamARN": "not-an-arn" }),
            envelope: Envelope::StreamStack,
            clause: "Value at 'streamARN' failed to satisfy constraint: Member must satisfy \
                     regular expression pattern: arn:[a-z\\d-]+:kinesisvideo:...",
```

Test coverage of the pattern on a tag key: none. tests/all/stream_tags.rs:687-726 pins only the LENGTH refusals (empty key, over-long key) for `/tagStream` and `/untagStream`, and tests/all/stream_tags.rs:764-809 round-trips keys at the length bounds; no test sends a key outside `TagKey`'s character class, so nothing pins today's acceptance.

## Steps to Reproduce

1. POST /createStream {"StreamName": "pattern-probe", "DataRetentionInHours": 1} and wait out state::STREAM_ACTIVATION_SPAN
2. POST /tagStream {"StreamName": "pattern-probe", "Tags": {"bad!key": "v"}} — answers HTTP 200, although '!' is outside TagKey's modelled @pattern character class
3. POST /listTagsForStream {"StreamName": "pattern-probe"} — the response reports Tags {"bad!key": "v"}, i.e. a TagKey that violates the pattern the model declares for it
4. POST /untagStream {"StreamName": "pattern-probe", "TagKeyList": ["bad!key"]} — the same string is now a LIST member, which src/ops/untag_stream.rs:157-160 says the request walk checks against TagKey's @pattern, so the removal is refused 400 and the tag the service accepted cannot be deleted
5. Same with a value: POST /tagStream {"StreamName": "pattern-probe", "Tags": {"k": "v!"}} — accepted, although TagValue's @pattern rejects it
6. Same at create time: POST /createStream {"StreamName": "planted", "Tags": {"bad!key": "v"}} — accepted, since CreateStream reaches the same unchecked map
