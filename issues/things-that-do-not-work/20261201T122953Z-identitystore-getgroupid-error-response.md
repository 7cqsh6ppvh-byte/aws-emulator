Issue-Severity: LOW
Issue-Gap-Class: error-response
Issue-Commit: b82ff5413592da5f1498511c1eacbdc061ec184b

# GetGroupId's non-string AttributeValue refusal skips the crate's one document-kind renderer its GetUserId sibling calls

_Filed: 2026-12-01T12:29:53Z_
_Operation: GetGroupId | Class: error-response_

> _Note: this issue was identified against the code base at commit `b82ff5413592da5f1498511c1eacbdc061ec184b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

Both `GetGroupId` and `GetUserId` take the same modelled `AlternateIdentifier` union and refuse the same way when `UniqueAttribute.AttributeValue` is not a string. This crate has exactly ONE renderer for "which JSON type arrived" — `crate::state::attribute_value_kind` (declared in `src/state/attribute_text.rs` with the doc "Which JSON type a document carries, for a refusal that says what arrived") — and `GetUserId` imports it (`use crate::state::attribute_value_kind as kind;`) and ends its refusal with `, got {kind}`. `GetGroupId`'s identical refusal neither imports nor calls that helper: its message stops at "must be a string for the displayName attribute" and never says what did arrive, so one request shape (a number, an array, an object, a boolean in `AttributeValue`) gets two different answers depending on which of the two sibling resolvers was addressed. The crate's own suite states the rule the two must share — "One JSON type, one noun, whichever operation refused" — and exercises it for `GetUserId` and `UpdateUser` only, leaving `GetGroupId` the one path of that class outside it. This is the same defect class a FIXED issue already corrected on the sibling (`GetUserId hand-rolls a second copy of the crate's document-kind helper`), applied there and not here.

## Evidence

The shared helper this crate states once — services/service-com-amazonaws-identitystore-awsidentitystore/src/state/attribute_text.rs:151-161:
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
The sibling resolver CALLS it for exactly this refusal — services/service-com-amazonaws-identitystore-awsidentitystore/src/ops/get_user_id.rs:92 and :252-258:
```rust
use crate::state::attribute_value_kind as kind;
```
```rust
                let ::aws_smithy_types::Document::String(value) = &attribute.attribute_value else {
                    return Err(Self::validation(format!(
                        "AlternateIdentifier.UniqueAttribute.AttributeValue must be a string for \
                         AttributePath {path}, got {}",
                        kind(&attribute.attribute_value)
                    )));
                };
```
The path under review does NOT — services/service-com-amazonaws-identitystore-awsidentitystore/src/ops/get_group_id.rs:247-257 (and the file imports nothing from `crate::state` for it; `grep 'attribute_value_kind' src/ops/get_group_id.rs` → no match):
```rust
                // `DisplayName` is a string, so only a string value can match one. The
                // value itself stays out of the message: it is `@sensitive`.
                match &attribute.attribute_value {
                    ::aws_smithy_types::Document::String(display_name) => {
                        Ok(Self::DisplayName(display_name))
                    }
                    _ => Err(invalid(format!(
                        "AlternateIdentifier.UniqueAttribute.AttributeValue must be a string \
                         for the {GROUP_UNIQUE_ATTRIBUTE_PATH} attribute"
                    ))),
                }
```
The rule the crate's own suite states for this refusal — services/service-com-amazonaws-identitystore-awsidentitystore/tests/all/get_user_id.rs:598-600:
```rust
        // One JSON type, one noun, whichever operation refused: the sibling WRITE path
        // reports the same type with the same word. An explicit JSON `null` is how an
        // update REMOVES an attribute, so that row has no refusal to compare against.
```
and the same file's reader of that clause, tests/all/get_user_id.rs:543-549:
```rust
/// The noun a refusal uses for the JSON type that arrived: the text after the clause's
/// `got `, which is how a message that has to say what arrived ends.
fn reported_kind(message: &str, case: &str) -> String {
```
Test coverage: `a_non_string_attribute_value_is_refused_in_the_service_s_one_noun_for_that_json_type` (tests/all/get_user_id.rs:563-619) drives GetUserId and UpdateUser; `grep -n 'must be a string' tests/` matches only that file, so no row exercises GetGroupId's clause and nothing in the crate justifies the divergence.

## Steps to Reproduce

1. Boot the emulator and use the seeded identity store id `d-9067f3a1c2` (`state::SEED_IDENTITY_STORE_ID`).
2. POST / with `X-Amz-Target: AWSIdentityStore.GetGroupId` and body `{"IdentityStoreId":"d-9067f3a1c2","AlternateIdentifier":{"UniqueAttribute":{"AttributePath":"displayName","AttributeValue":42}}}` → 400 ValidationException whose message is `AlternateIdentifier.UniqueAttribute.AttributeValue must be a string for the displayName attribute` — it never says what arrived.
3. POST / with `X-Amz-Target: AWSIdentityStore.GetUserId` and body `{"IdentityStoreId":"d-9067f3a1c2","AlternateIdentifier":{"UniqueAttribute":{"AttributePath":"userName","AttributeValue":42}}}` → 400 ValidationException whose message ends `, got a number`, the noun produced by `crate::state::attribute_value_kind`.
4. Repeat step 2 with `"AttributeValue": ["x"]` and with `"AttributeValue": {"a":1}` → the same single message every time, so a caller cannot tell an array from an object from a number, while the sibling operation distinguishes all three through the crate's one renderer.
