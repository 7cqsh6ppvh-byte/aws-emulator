Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: deeaff7be6b2f1bdc6776eab9e07845a9d804239

# The map-entry shadow-walk and its clause builder are implemented twice in state.rs, once per entry half

_Filed: 2026-12-06T23:54:05Z_
_Operation: CreateInvestigationGroup | Class: maintainability_

> _Note: this issue was identified against the code base at commit `deeaff7be6b2f1bdc6776eab9e07845a9d804239`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`crate::state` applies the two modelled-constraint classes the centralized walk never reaches — a map entry's KEY, and a map value that is itself a bounded collection — through two code paths that are the SAME four-step computation written out twice:

1. a shape descriptor struct holding `(the map member a clause names, a member Schema carrying the re-declared modelled traits)`;
2. a `SerializableStruct` shadow writer driven over the framework walk;
3. a `satisfies_*` predicate that is literally `validate(<shadow>, &CHECKED_MAP_ENTRY_SCHEMA).is_empty()`;
4. a `*_clause` builder that is `.any(|x| !satisfies_*(..)).then(|| constraint_clause(shape.member, &<map_*_set_requirement>(&requirement_bundle(<schema>.traits()))))`.

Steps 1, 3 and 4 are byte-for-byte the same logic in both copies; the only real difference is the shadow writer (`write_string` of one key vs `write_list` of `size` elements) and which of the two shared renderers (`map_key_set_requirement` / `map_value_set_requirement`) words the requirement. Because the branch and the clause composition exist twice, the two halves can drift: a change to how an entry refusal is judged (for example whether the clause is stated at the map member, or whether the requirement bundle is read off the re-declared schema) has to be made in two places, and the crate's own test suite treats the two as one rule (`tests/all/modelled_map_key_constraints.rs:19-24`: "The second half of the same class ... is refused the same way").

The two paths can be collapsed into one helper parameterised by the shadow writer and the requirement renderer, with the two descriptor structs becoming one. Every clause string, every status, and every existing test assertion stay exactly as they are — only the duplication goes.

## Evidence

Copy 1 — the KEY half, `services/service-com-amazonaws-aiops-aiops/src/state.rs:899-1032`:

```rust
struct MapKeyShape {
    member: &'static str,
    key: &'static Schema,
}
...
fn satisfies_key_shape(member: &'static Schema, key: &str) -> bool {
    validate(
        &CheckedKey {
            member,
            value: key,
        },
        &CHECKED_MAP_ENTRY_SCHEMA,
    )
    .is_empty()
}

fn map_keys_clause<'a>(
    shape: &MapKeyShape,
    keys: impl IntoIterator<Item = &'a String>,
) -> Option<String> {
    keys.into_iter()
        .any(|key| !satisfies_key_shape(shape.key, key))
        .then(|| {
            constraint_clause(
                shape.member,
                &::service_common::validation_message::map_key_set_requirement(
                    &requirement_bundle(shape.key.traits()),
                ),
            )
        })
}
```

Copy 2 — the VALUE-COLLECTION half, `services/service-com-amazonaws-aiops-aiops/src/state.rs:1087-1153`:

```rust
struct MapValueCollectionShape {
    member: &'static str,
    value: &'static Schema,
}
...
fn satisfies_value_collection_shape(member: &'static Schema, size: usize) -> bool {
    validate(
        &CheckedValueCollection { member, size },
        &CHECKED_MAP_ENTRY_SCHEMA,
    )
    .is_empty()
}

fn map_value_collections_clause<'a>(
    shape: &MapValueCollectionShape,
    values: impl IntoIterator<Item = &'a Vec<String>>,
) -> Option<String> {
    values
        .into_iter()
        .any(|value| !satisfies_value_collection_shape(shape.value, value.len()))
        .then(|| {
            constraint_clause(
                shape.member,
                &::service_common::validation_message::map_value_set_requirement(
                    &requirement_bundle(shape.value.traits()),
                ),
            )
        })
}
```

Both copies are composed by the one entry point the handlers call, `services/service-com-amazonaws-aiops-aiops/src/state.rs:1172-1189`:

```rust
pub fn map_entry_rejection(
    tags: Option<&HashMap<String, String>>,
    chatbot_notification_channel: Option<&HashMap<String, Vec<String>>>,
) -> Option<String> {
    let clauses: Vec<String> = [
        tags.and_then(|tags| map_keys_clause(&TAGS_KEYS, tags.keys())),
        chatbot_notification_channel.and_then(|channel| {
            map_keys_clause(&CHATBOT_NOTIFICATION_CHANNEL_KEYS, channel.keys())
        }),
        chatbot_notification_channel.and_then(|channel| {
            map_value_collections_clause(&CHATBOT_NOTIFICATION_CHANNEL_VALUES, channel.values())
        }),
    ]
```

That the two are ONE rule is the crate's own statement, `services/service-com-amazonaws-aiops-aiops/src/state.rs:1158-1160`:

```
/// The two classes the centralized walk never applies, in one rule: a map entry's KEY,
/// which the walk captures as a path segment and never checks, and a value that is itself
/// a COLLECTION, whose own `@length` the walk cannot tell from the enclosing collection's.
```

and `services/service-com-amazonaws-aiops-aiops/src/state.rs:1051-1053`:

```
// Nothing about constraint checking is reimplemented, exactly as for a map's keys above:
// the value shape is re-declared in the framework's own form ... and the decision is
// [`validate`], the same walk the request boundary runs
```

First caller: `services/service-com-amazonaws-aiops-aiops/src/ops/create_investigation_group.rs:257-260` (`crate::state::map_entry_rejection(input.tags.as_ref(), input.chatbot_notification_channel.as_ref())`); the other callers are `src/ops/update_investigation_group.rs:204-206` and `src/ops/tag_resource.rs:164`.

Test coverage that must stay green and unchanged: `tests/all/modelled_map_key_constraints.rs` — its `key_clause(...)` rows (e.g. lines 465, 789) pin copy 1 and its `value_clause(...)` rows (lines 790, 809) pin copy 2, and its header at lines 19-24 names the value-collection half "the second half of the same class"; also `tests/all/map_member_refusal_paths.rs` (how a map value's refusal is worded) and `tests/all/error_message_rules.rs`.

## Steps to Reproduce

1. Open `services/service-com-amazonaws-aiops-aiops/src/state.rs` and read the KEY half at lines 899-1032: `struct MapKeyShape`, `struct CheckedKey`, `fn satisfies_key_shape`, `fn map_keys_clause`.
2. Read the VALUE-COLLECTION half at lines 1087-1153: `struct MapValueCollectionShape`, `struct CheckedValueCollection`, `fn satisfies_value_collection_shape`, `fn map_value_collections_clause`.
3. Diff the two: the descriptor structs have the same two fields, both `satisfies_*` bodies are `validate(<shadow>, &CHECKED_MAP_ENTRY_SCHEMA).is_empty()`, and both `*_clause` bodies are the same `.any(|..| !satisfies_*(..)).then(|| constraint_clause(shape.member, &<renderer>(&requirement_bundle(<schema>.traits()))))` — only the shadow writer and the renderer differ.
4. Confirm both are reached from the single entry point `map_entry_rejection` (state.rs:1172-1189), which the three handlers call, so the duplication is internal to one rule rather than two separate rules.
5. Confirm the crate itself calls them one rule (state.rs:1158-1160 and 1051-1053) and that `tests/all/modelled_map_key_constraints.rs` exercises both halves in one suite, so collapsing them to a single helper parameterised by the shadow writer and the requirement renderer changes no response and no assertion.
