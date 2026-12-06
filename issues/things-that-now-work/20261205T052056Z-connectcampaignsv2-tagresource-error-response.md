Issue-Severity: MEDIUM
Issue-Gap-Class: error-response
Issue-Commit: 7409d21a9f2787bc7bdcfed216356424a846bbf3

# A numeric tag key over TagKey's length maximum is refused with a clause stated at 'tags' quoting TagValue's bounds, because the map-entry path it builds is indistinguishable from a list-element path

_Filed: 2026-12-05T05:20:56Z_
_Operation: TagResource | Class: error-response_

> _Note: this issue was identified against the code base at commit `7409d21a9f2787bc7bdcfed216356424a846bbf3`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`crate::state::map_keys_violation` names an offending tag key with the framework's map-entry path spelling, `<member>.<key>.member` (`constraints::path::entry`), and hands the violation to `crate::service::validation::stated`. That renderer's FIRST branch is `list_of_element`, which recognises a LIST-ELEMENT path by exactly the same shape — `<collection>.<1-based position>.member` — and accepts the middle segment as a position whenever it is all ASCII digits. `TagKey`'s modelled `@pattern` `^(?!aws:)[a-zA-Z+-=._:/]+$` admits the digits `0-9` (they sit inside the `+`..`=` range of that character class, which is exactly what `tag_key_characters_allowed` implements), so a tag key made only of digits is a key the model allows, and a digits-only key longer than `TAG_KEY_MAX_LENGTH` (128) is one the handler must refuse.

For such a key the two spellings collide. `list_of_element("tags.111…1.member")` returns `Some("tags")`, so the element-grouping branch wins and the per-key clause the helper built is thrown away. The clause is then stated at the COLLECTION member `tags`, carrying the element constraint set `element_constraints_declared` reads off this crate's own `TAG_RESOURCE_INPUT_SCHEMA` — and for a MAP member the vendored codegen hangs the VALUE shape's constraints there ("Map *keys* are not captured"), so the set is `TagValue`'s `@length(0, 256)`. The refusal therefore tells the caller the member "must have length less than or equal to 256 / greater than or equal to 0" about a key that was refused for exceeding 128, and names no key at all: `quoted_collection` tries to `parse::<usize>()` the 129-digit segment, that overflows, the element is dropped and the clause degrades to `Value at 'tags' …`.

So one and the same rule — `TagKey`'s `@length` — is answered with two differently shaped refusals, and which one a caller gets is decided by whether the key happens to be numeric. The letters case states the key and the correct 128 bound; the digits case states neither. The same helper and the same `"tags"` member path are used by `CreateCampaign` (create_campaign.rs:270), so that operation answers the same wrong clause for the same key.

The defect is the collision between the two path spellings, not the value of either bound: nothing in the crate decides which shape a tag-key refusal takes on the digit-ness of the key, and `map_keys_violation` documents itself as the one place that is decided.

## Evidence

The helper builds a map-entry path and renders it through this crate's seam — services/service-com-amazonaws-connectcampaignsv2-amazonconnectcampaignservicev2/src/state.rs:214-224 and :244-261:

```
/// Why the keys of the MAP at `member` are a bad request, each judged by
/// `violation_kind`, or `None` when that finds nothing wrong with any of them.
///
/// A map's KEY never reaches the boundary walk: ... So
/// every key shape this service has to weigh itself goes through here, which is the one
/// place the shape of such a refusal is decided — which keys are reported, in which
/// order, how an offending key is named and how much of it is echoed.
```

```
            Some(::smithy_server_runtime::Violation {
                // The path names the offending key, the spelling the boundary walk's
                // own path builder gives a map entry.
                path: format!(
                    "{member}.{}",
                    ::aws_smithy_schema_server::constraints::path::entry(&echoed)
                ),
```

That spelling is structurally identical to a list element's — vendor/smithy-schema-server/src/constraints.rs:86-96:

```
    /// A list element names its 1-based position, then the collection step.
    pub fn element(position: usize) -> String {
        format!("{position}.{COLLECTION_STEP}")
    }

    /// A map entry names its key, then the collection step. ...
    pub fn entry(key: &str) -> String {
        format!("{key}.{COLLECTION_STEP}")
    }
```

and the renderer accepts any all-digit middle segment as a position — services/common/src/validation.rs:3080-3085:

```
pub fn list_of_element(leaf_path: &str) -> Option<&str> {
    let head = leaf_path.strip_suffix(".member")?;
    let (list, position) = head.rsplit_once('.')?;
    let is_position = !position.is_empty() && position.bytes().all(|byte| byte.is_ascii_digit());
    (is_position && !list.is_empty()).then_some(list)
}
```

The element branch is tried FIRST, ahead of every other clause shape — services/common/src/validation_message.rs:2342-2363:

```
    for violation in &restated_violations(violations, quote_pattern) {
        let clause = list_of_element(&violation.path)
            .and_then(|collection| {
                let quoted = quoted_collection(collection);
                match element_set(collection) {
                    Some(requirement) => Some(stated_element_clause(...)),
                    None => element_set_clause(collection, input_schemas, quote_pattern, quoted.as_deref()),
                }
            })
```

and the set it nests is read off this crate's own registered input schemas, among them the one carrying `tags` — src/service/validation.rs:96 and :123:

```
        t::CREATE_CAMPAIGN_INPUT_SCHEMA,
...
        t::TAG_RESOURCE_INPUT_SCHEMA,
```

with `tags` derived, so the codegen hangs the VALUE shape's constraints on that map member — src/ops/types/tag_resource_types.rs:14-19 (`#[smithy_macros::smithy(shape = "...#TagResourceRequest")] ... pub tags: std::collections::HashMap<String, String>`) and vendor/smithy-macros/src/lib.rs:2646-2653:

```
        // For a collection member whose scalar *leaf* shape carries its own
        // constraints ... attach them to this collection member via an
        // `ElementConstraintsTrait` wrapper. The validating walk runs them on
        // each scalar element/value at the element's path. ... Map *keys*
        // are not captured.
```

The digits are admissible key characters, which is what makes a digits-only key reachable — src/state.rs:149 and :155-161:

```
pub const TAG_KEY_PATTERN: &str = "^(?!aws:)[a-zA-Z+-=._:/]+$";
...
fn tag_key_characters_allowed(key: &str) -> bool {
    key.chars()
        .all(|c| matches!(c, 'a'..='z' | 'A'..='Z' | '_' | '+'..='='))
}
```

and the bound the key actually broke is 128, not the 256 the clause states — src/state.rs:145 (`pub const TAG_KEY_MAX_LENGTH: usize = 128;`) versus `TagValue`'s `@length(min: 0, max: 256)` (`smithy_query(query="shape", shape="TagValue")`).

The key is dropped from the clause because its digits overflow `usize` — src/service/validation.rs:149-157:

```
            let position = violation
                .path
                .trim_end_matches(".member")
                .rsplit('.')
                .next()?
                .parse::<usize>()
                .ok()?;
```

Test coverage: the per-key shape is pinned for LETTER keys only, so the numeric case is unpinned. tests/all/tag_key_refusal.rs:206-217 asserts `"Value '{key}' at '{MEMBER}.{key}.member' failed to satisfy constraint: {requirement}"` with `MEMBER = "tags"` (:41), and every over-long key in the suite is built from letters — tests/all/tag_key_refusal.rs:257 (`let too_long = "a".repeat(TAG_KEY_MAX_LENGTH + 1);`), tests/all/tag_key_rules.rs:160-161 and :378, tests/all/tag_removal.rs:348. The same crate's unit test proves the grouped branch really does replace a positional clause for a member of these schemas — src/service/validation.rs:358-371 asserts a `campaignIds.1.member` violation renders as `Value '[not a valid id!]' at 'campaignIds' …`.

## Steps to Reproduce

1. Register a Connect instance, onboard it (`PUT /v2/connect-instance/{id}/onboarding` with `{"encryptionConfig": {"enabled": false}}`), wait out `ONBOARDING_JOB_DURATION`, then `PUT /v2/campaigns` with that `connectInstanceId`, a `name` and a single-channel `channelSubtypeConfig`; note the returned `arn`.
2. Send `POST /v2/tags/{arn}` with body `{"tags": {"<129 letters, e.g. \"a\" x 129>": "v"}}`. The 400 `ValidationException` reads `1 validation error detected: Value '<key>' at 'tags.<key>.member' failed to satisfy constraint: Member must have length less than or equal to 128` — the clause tests/all/tag_key_refusal.rs:206-217 pins.
3. Send `POST /v2/tags/{arn}` with body `{"tags": {"<129 digits, e.g. \"1\" x 129>": "v"}}` — a key `TagKey`'s `@pattern` admits character-wise (src/state.rs:155-161) and whose length the same shape refuses.
4. Read the 400 body: `list_of_element` (services/common/src/validation.rs:3080-3085) accepts the 129-digit segment as a list position, so the clause is stated at `'tags'` and nests `TagValue`'s element set instead — `Value at 'tags' failed to satisfy constraint: Member must satisfy constraint: [Member must have length less than or equal to 256, Member must have length greater than or equal to 0]`. It names neither the offending key nor the 128 bound the key broke, and states a 256 bound that is not the key shape's.
5. Repeat step 3 against `PUT /v2/campaigns` with `"tags": {"<129 digits>": "v"}` (create_campaign.rs:269-278 calls the same `tag_keys_violation("tags", …)`): the same wrong clause is returned, so the two operations tests/all/tag_key_refusal.rs:18-19 requires to agree disagree with their own pinned wording.
