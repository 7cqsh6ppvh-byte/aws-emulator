Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: 635e7ef1be9a5f062ae4a8f075e9df71f9045684

# The tag plane's not-found refusal is hand-rolled in state.rs where service_common::tagging_refusal — already a dependency — is the one reading of that layer

_Filed: 2026-12-02T00:18:02Z_
_Operation: TagResource | Class: maintainability_

> _Note: this issue was identified against the code base at commit `635e7ef1be9a5f062ae4a8f075e9df71f9045684`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

The three ARN-addressed tag operations of this crate (`ListTagsForResource`, `TagResource`, `UntagResource`) all refuse an ARN that resolves to no contact through `crate::state::tagged_resource_not_found`, which transcribes the resource-tagging layer's vocabulary locally: its wire error code, its fixed sentence, a status, and a rendering through the generic synthetic `smithy.framework#UnmodeledError` shape of `crate::scaffolded`.

The workspace already owns that vocabulary once, in `service_common::tagging_refusal` — a module of `service-common`, which this crate already depends on and already names for two other cross-service rules (`no_content_responses::without_content` in `src/service.rs`, `page_tokens::PageTokenKey` in `src/state.rs`). That module says in so many words that it exists so two services answering this layer cannot drift in "code, status or wording", and it carries the very same two literals this crate re-spells, plus the layer's own `smithy.framework#NotFoundException` schema with the single lower-case `message` member.

Because the copy is local, it has already drifted from the shared reading in one of the three things the shared module lists (status: the local copy says 404, the shared class says 400). The RESPONSE MUST NOT CHANGE — the 404 and the `NotFoundException` code are pinned by six of this crate's suites and by the resolution of an earlier trace-based issue — so the fix is the one a sibling service already demonstrates: name the shared constants (and, if desired, the shared schema) and keep this service's own status, exactly as `service-com-amazonaws-controltower-awscontroltowerapis` does. The strings are identical, so every response byte and every existing assertion stays as it is, and the local transcription stops being a second source of truth that can drift again.

## Evidence

Hand-rolled span — services/service-com-amazonaws-notificationscontacts-notificationscontacts/src/state.rs:706-732:
```
pub const TAGGING_NOT_FOUND_CODE: &str = "NotFoundException";

/// The HTTP status that refusal carries.
pub const TAGGING_NOT_FOUND_STATUS: u16 = 404;
...
const TAGGED_RESOURCE_NOT_FOUND: &str = "Resource was not found";
...
pub fn tagged_resource_not_found<E>() -> crate::scaffolded::Scaffolded<E> {
    crate::scaffolded::Scaffolded::unmodeled(
        TAGGING_NOT_FOUND_CODE,
        TAGGING_NOT_FOUND_STATUS,
        TAGGED_RESOURCE_NOT_FOUND,
    )
}
```
called by all three tag handlers, e.g. src/ops/tag_resource.rs:181-183 (`.ok_or_else(crate::state::tagged_resource_not_found)?`), src/ops/untag_resource.rs:179-181, src/ops/list_tags_for_resource.rs:162-164.

The crate API that replaces it — services/common/src/tagging_refusal.rs:22-27:
```
//! Neither shape is in any model, so both are spelled here in the `smithy.framework`
//! namespace the scaffold reserves for a shape no model declares, and they live in this
//! shared crate for the reason the rest of this module tree does: two services answering
//! the same layer must not drift in code, status or wording.
```
with the same two values this crate re-spells — services/common/src/tagging_refusal.rs:34 `pub const TAG_NOT_FOUND_MESSAGE: &str = "Resource was not found";` and :40 `pub const TAG_NOT_FOUND_ERROR_CODE: &str = "NotFoundException";` — and the layer's own shape at :78-86 (`smithy.framework#NotFoundException` with one `message` member, which renders the identical body this crate renders through `UNMODELED_SCHEMA`, src/scaffolded.rs:203-211).

The drift the shared module exists to prevent is already visible: services/common/src/tagging_refusal.rs:42-45 `pub const TAG_NOT_FOUND_STATUS: u16 = 400;` against src/state.rs:709 `pub const TAGGING_NOT_FOUND_STATUS: u16 = 404;`.

The dependency is already in place — services/service-com-amazonaws-notificationscontacts-notificationscontacts/Cargo.toml:31 `service-common = { path = "../common" }` — and the crate already reaches other modules of it: src/service.rs:92 `use service_common::no_content_responses::without_content;` and src/state.rs:33 `pub use ::service_common::page_tokens::PageTokenKey;`.

Precedent for keeping this service's status while naming the shared vocabulary — services/service-com-amazonaws-controltower-awscontroltowerapis/src/state/tagging_refusal.rs:41-47:
```
pub const TAGGING_NOT_FOUND_ERROR_CODE: &str =
    ::service_common::tagging_refusal::TAG_NOT_FOUND_ERROR_CODE;
...
pub const TAGGING_NOT_FOUND_MESSAGE: &str =
    ::service_common::tagging_refusal::TAG_NOT_FOUND_MESSAGE;
```
with its own status kept at :99-103 (`Self::NotFound(_) => 404`).

Test coverage that must stay green and unchanged: tests/all/resource_tags.rs:33-41 transcribes `TAGGING_NOT_FOUND_CODE = "NotFoundException"` and `TAGGING_NOT_FOUND_STATUS = 404`, asserted from tests/all/resource_tags.rs, tests/all/resource_tag_writes.rs, tests/all/tag_mutation_success_status.rs, tests/all/tag_key_constraints.rs, tests/all/untag_resource_tag_keys.rs and tests/all/refusal_wording.rs. Naming the shared constants changes none of those values, so no response and no assertion moves; the shared 400 status must NOT be adopted.

## Steps to Reproduce

1. Read services/service-com-amazonaws-notificationscontacts-notificationscontacts/src/state.rs:697-732 — the tag plane's error code, status, sentence and rendering are spelled out locally and handed to `Scaffolded::unmodeled`.
2. Read services/common/src/tagging_refusal.rs:22-45 and :78-86 — the same layer's code, sentence and `NotFoundException` shape already live in `service-common`, with a module doc stating that they live there so two services answering the layer cannot drift in code, status or wording.
3. Diff the two readings: the code and the sentence are character-identical, while the status differs (404 locally against the shared 400) — the drift the shared module exists to prevent.
4. Confirm the dependency is already present (Cargo.toml:31) and already used for other shared rules (src/service.rs:92, src/state.rs:33), and that a sibling service already names these exact constants while keeping its own status (services/service-com-amazonaws-controltower-awscontroltowerapis/src/state/tagging_refusal.rs:41-47, :99-103).
5. Observe that replacing the two local literals with the shared constants leaves the answered 404 / `NotFoundException` / "Resource was not found" byte-identical, so tests/all/resource_tags.rs:38-41 and the five sibling suites asserting it remain unchanged.
