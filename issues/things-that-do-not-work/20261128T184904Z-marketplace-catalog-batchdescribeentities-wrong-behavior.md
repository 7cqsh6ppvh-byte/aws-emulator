Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: f0d546f71600abb0790d9939c74ace2c33c92fd7

# Hold the Errors map key of a batch read to the modelled EntityId length

_Filed: 2026-11-28T18:49:04Z_
_Operation: BatchDescribeEntities | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `f0d546f71600abb0790d9939c74ace2c33c92fd7`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

For an entry whose `EntityId` the handler has just determined is NOT an entity id, `BatchDescribeEntities` keys the per-entry failure under the RAW submitted value. The `Errors` map key targets the `EntityId` shape, which is `@length(min: 1, max: 255)` with `@pattern("^[a-zA-Z0-9][.a-zA-Z0-9/-]+[a-zA-Z0-9]$")`, so a 200 answer can carry a map key of any length and any characters the caller chose — the crate's own test sends a 1024-character id and expects it back as the key.

The inconsistency is inside ONE handler, two statements apart: the `error_message` of the same entry IS cut so it stays inside the length its own member declares (`BatchDescribeErrorMessageContent`'s 2048, via `crate::state::invalid_entity_id_message` -> `quoting`), while the KEY beside it — whose shape is bounded just as explicitly — is passed through untouched. Every other reported value of this crate is held to the shape that reports it: `ListTagsForResource` omits `Tags` entirely rather than report an empty list `TagList`'s `@length(min: 1)` excludes, and `ChangeSetSummaryListItem$EntityIdList` is omitted for the same reason. The handler's own justification for the key ("this operation's recorded answers report a malformed entry under the value the caller sent") explains WHY the asked-for value is used, but it does not make a 1024-character or empty key a value the `EntityId` shape that types the key can hold, so a client that validates the answer against the model cannot read the response at all.

## Evidence

Model (smithy_query query="shape" shape="Errors"): `"Errors": {"type": "map", "key": {"target": "EntityId", "length": {"min": 1, "max": 255}, "pattern": "^[a-zA-Z0-9][.a-zA-Z0-9/-]+[a-zA-Z0-9]$"}, "value": "BatchDescribeErrorDetail"}`, and `BatchDescribeEntitiesResponse$Errors` is documented "A map of errors returned, with <code>EntityId</code> as the key and <code>errorDetail</code> as the value."

Handler, src/ops/batch_describe_entities.rs:193-205 — the key is the raw value, the message is bounded:
```
            if !crate::state::is_entity_id(&request.entity_id) {
                errors.insert(
                    request.entity_id.clone(),
                    BatchDescribeErrorDetail {
                        error_code: Some(crate::state::BATCH_ERROR_VALIDATION.to_string()),
                        // The sentence quotes the submitted id cut to the room
                        // it leaves, so an entry of any length is reported
                        // inside `BatchDescribeErrorMessageContent`'s 2048.
                        error_message: Some(crate::state::invalid_entity_id_message(
```
The same rule applied to another reported value in this crate, src/ops/list_tags_for_resource.rs:201-203: "`TagList` is `@length(min: 1 …)`, so a resource carrying no tags reports no `Tags` member rather than an empty list that bound excludes." and src/state.rs:1267-1272: "`EntityIdList` is documented \"a maximum of 20 entities. It must contain at least one entity\", so a change set holding no entity id … reports NO member rather than an empty list that bound excludes."

Existing test coverage pins the out-of-contract key, tests/all/modelled_member_lengths.rs:512-514 and :560:
```
    let far_past = entity_id(1024);
…
        let reported_code = answer.text(&format!("/Errors/{asked}/ErrorCode"));
```
and the assertion beside it (:567-573) checks only that `ErrorMessage` "must stay inside its modelled {EXCEPTION_MESSAGE_MAX} characters" — nothing checks the key against `EntityId`'s 255.

## Steps to Reproduce

1. POST /BatchDescribeEntities with `{"EntityRequestList": [{"Catalog": "AWSMarketplace", "EntityId": "<1024 alphanumeric characters>"}]}`
2. Observe HTTP 200 with a body whose `Errors` object has one key: the 1024-character value that was sent
3. Compare with the `Errors` map key shape in the model (`EntityId`, `@length(min: 1, max: 255)`, `@pattern(^[a-zA-Z0-9][.a-zA-Z0-9/-]+[a-zA-Z0-9]$)`): the key is four times the modelled maximum, while the `ErrorMessage` in the same entry was deliberately kept inside its own modelled 2048
4. Repeat with `"EntityId": "bad entity id!"` to see a key carrying characters the key's pattern admits nowhere
