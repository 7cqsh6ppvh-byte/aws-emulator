Issue-Severity: MEDIUM
Issue-Gap-Class: error-response
Issue-Commit: dd2ce936f520df30d6f460ba37dade183dd57fe5

# Errors map is keyed by an unvalidated EntityId, so a malformed or over-long entry id produces a map key outside the modelled key shape

_Filed: 2026-12-01T18:34:06Z_
_Operation: BatchDescribeEntities | Class: error-response_

> _Note: this issue was identified against the code base at commit `dd2ce936f520df30d6f460ba37dade183dd57fe5`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`BatchDescribeEntities` judges each `EntityRequest$EntityId` in the handler (the member carries `skip_validation`), and for an entry that fails `is_entity_id` it inserts an `Errors` entry keyed by `request.entity_id.clone()` — the raw submitted value, of any length and any form.

The `Errors` map's KEY targets `EntityId`, which the model bounds with `@length(min: 1, max: 255)` and `@pattern("^[a-zA-Z0-9][.a-zA-Z0-9/-]+[a-zA-Z0-9]$")`. Since the only entries keyed this way are exactly the ones the handler just decided are NOT entity ids, every such key is, by construction, a value that key shape forbids: a 1024-character id becomes a 1024-character map key (4x the modelled max), and an id carrying `_` (admitted by `ResourceId`, refused by `EntityId`) becomes a key outside the key pattern. The response therefore leaves the shape the model declares for it.

The same code path takes the opposite care one line down: the entry's `ErrorMessage` is routed through `invalid_entity_id_message`, which cuts the quoted id so the VALUE stays inside `BatchDescribeErrorMessageContent`'s 2048 — the identical concern on the sibling member of the same map entry — while the key, bounded by the same model at 255, is emitted verbatim. This also breaks the rule the crate states for every other member whose boundary validation it replaces.

## Evidence

Smithy — the key shape of the map this handler fills (smithy_query query="shape" shape="Errors"):
```
"Errors": {"type": "map", "key": {"target": "EntityId", "length": {"min": 1, "max": 255}, "pattern": "^[a-zA-Z0-9][.a-zA-Z0-9/-]+[a-zA-Z0-9]$"}, "value": "BatchDescribeErrorDetail"}
```

Handler — services/service-com-amazonaws-marketplacecatalog-awsmpseymour/src/ops/batch_describe_entities.rs:193-206:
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
                            &request.entity_id,
                        )),
                    },
                );
```
The value is cut to its modelled bound; the key it is stored under is not.

The crate's own stated rule, broken here — services/service-com-amazonaws-marketplacecatalog-awsmpseymour/src/state.rs:4118-4128 (`ENTITY_MEMBER_MAX`, the 255 of `EntityId`):
```
/// A member whose boundary validation this service replaces with a predicate of
/// its own is still bounded by it: the predicate stands in for the whole
/// constraint, length included, so no value past it is accepted, stored or
/// served back in a shape that forbids it.
pub const ENTITY_MEMBER_MAX: usize = 255;
```
and state.rs:4495-4513 confirms `ENTITY_ID_PATTERN` / `is_entity_id` is the predicate standing in for that shape, naming "the `EntityDetails` / `Errors` map keys of `BatchDescribeEntities`" among the members that target `EntityId`.

Test coverage: services/service-com-amazonaws-marketplacecatalog-awsmpseymour/tests/all/modelled_member_lengths.rs:504-579 (`a_batch_read_bounds_each_entity_id_by_its_modelled_length`) sends `entity_id(1024)` and asserts only that the entry's `ErrorMessage` stays "inside its modelled {EXCEPTION_MESSAGE_MAX} characters" (line 569-573) while reading the entry at `/Errors/{asked}` — i.e. it exercises the 1024-character KEY and asserts nothing about the key's own modelled bound.

## Steps to Reproduce

1. POST /BatchDescribeEntities with body {"EntityRequestList":[{"Catalog":"AWSMarketplace","EntityId":"<a 1024-character value of letters and digits>"}]}.
2. Observe HTTP 200 with an Errors map whose single key is the full 1024-character value, although the Errors key shape is EntityId with @length(min: 1, max: 255).
3. Repeat with {"EntityRequestList":[{"Catalog":"AWSMarketplace","EntityId":"ent_1"}]} (an underscore: admitted by ResourceId, refused by EntityId's pattern).
4. Observe HTTP 200 with an Errors map keyed by "ent_1", a key outside the modelled key pattern ^[a-zA-Z0-9][.a-zA-Z0-9/-]+[a-zA-Z0-9]$ — the entry's ErrorMessage, by contrast, is cut to stay inside its own modelled length.
