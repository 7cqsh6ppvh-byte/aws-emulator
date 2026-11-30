Issue-Severity: LOW
Issue-Gap-Class: error-response
Issue-Commit: af477f5d137866326cc08c1d2562804986bcb9bf

# GetUserId hand-rolls a second copy of the crate's document-kind helper and words a JSON array as "a list" where the shared helper words it "an array"

_Filed: 2026-11-29T18:58:14Z_
_Operation: GetUserId | Class: error-response_

> _Note: this issue was identified against the code base at commit `af477f5d137866326cc08c1d2562804986bcb9bf`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`crate::state::attribute_value_kind` is this crate's one answer to "which JSON type does this `Document` carry", written for the refusal messages that have to say what arrived instead of a usable value; `UpdateUser` imports it (`use crate::state::attribute_value_kind as kind;`).

`GetUserId` needs exactly the same answer for its `AlternateIdentifier.UniqueAttribute.AttributeValue` refusal, but instead of calling that helper it carries a private `document_kind` with the same six-arm match — and the copy has already DRIFTED: the array arm says "a list" where the shared helper says "an array". So one service answers two different nouns for one JSON type depending on which operation refused the request: `UpdateUser` with an array where a string belongs says "... got an array", `GetUserId` with the same array in its `AttributeValue` says "... got a list".

The defect is the second copy: one path calls the existing helper, the other needing the same thing does not, and the two spellings prove the copies can drift. Nothing in the crate justifies a separate wording for this operation (there is no comment to that effect and no test asserts the text — tests/all/get_user_id.rs only asserts the status and the error code).

## Evidence

The crate's one helper, services/service-com-amazonaws-identitystore-awsidentitystore/src/state/attribute_text.rs:151-161:
```rust
/// Which JSON type a document carries, for a refusal that says what arrived.
pub fn attribute_value_kind(value: &Document) -> &'static str {
    match value {
        Document::Object(_) => "an object",
        Document::Array(_) => "an array",
        Document::Number(_) => "a number",
        Document::String(_) => "a string",
        Document::Bool(_) => "a boolean",
        Document::Null => "null",
    }
}
```
reached by the sibling write path, services/service-com-amazonaws-identitystore-awsidentitystore/src/ops/update_user.rs:119:
```rust
use crate::state::attribute_value_kind as kind;
```

The second copy, services/service-com-amazonaws-identitystore-awsidentitystore/src/ops/get_user_id.rs:327-338:
```rust
/// The kind of a document, for the message of a refusal that must not quote the value
/// itself.
fn document_kind(document: &::aws_smithy_types::Document) -> &'static str {
    match document {
        ::aws_smithy_types::Document::Object(_) => "an object",
        ::aws_smithy_types::Document::Array(_) => "a list",
        ::aws_smithy_types::Document::Number(_) => "a number",
        ::aws_smithy_types::Document::String(_) => "a string",
        ::aws_smithy_types::Document::Bool(_) => "a boolean",
        ::aws_smithy_types::Document::Null => "null",
    }
}
```
and where it reaches the wire, services/service-com-amazonaws-identitystore-awsidentitystore/src/ops/get_user_id.rs:242-248:
```rust
                let ::aws_smithy_types::Document::String(value) = &attribute.attribute_value else {
                    return Err(Self::validation(format!(
                        "AlternateIdentifier.UniqueAttribute.AttributeValue must be a string for \
                         AttributePath {path}, got {}",
                        document_kind(&attribute.attribute_value)
                    )));
                };
```

No test pins the divergent text: tests/all/get_user_id.rs:363-392 (`an_identifier_the_service_resolves_no_user_by_is_refused`) drives the row `("a list userName value", unique_attribute("userName", json!(["refusals"])))` and asserts only `400` / `"ValidationException"` through `refused(..)`.

## Steps to Reproduce

1. Boot the emulator and address the seeded store (`state::SEED_IDENTITY_STORE_ID`, `d-9067f3a1c2`).
2. POST / with `X-Amz-Target: AWSIdentityStore.CreateUser` and `{"IdentityStoreId":"d-9067f3a1c2","UserName":"ada"}` → 200 with a minted `UserId`.
3. POST / with `X-Amz-Target: AWSIdentityStore.GetUserId` and `{"IdentityStoreId":"d-9067f3a1c2","AlternateIdentifier":{"UniqueAttribute":{"AttributePath":"userName","AttributeValue":["ada"]}}}` → 400 ValidationException whose message ends `got a list`.
4. POST / with `X-Amz-Target: AWSIdentityStore.UpdateUser` and `{"IdentityStoreId":"d-9067f3a1c2","UserId":"<id>","Operations":[{"AttributePath":"displayName","AttributeValue":["Ada"]}]}` → 400 ValidationException whose message ends `got an array`, for the same JSON type, from the crate's shared helper.
5. Compare src/ops/get_user_id.rs:329-337 with src/state/attribute_text.rs:152-160: the same match written twice, one arm already spelled differently.
