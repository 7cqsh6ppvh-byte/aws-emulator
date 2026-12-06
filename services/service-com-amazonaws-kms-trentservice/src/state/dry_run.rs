// SPDX-License-Identifier: CC0-1.0

//! What a `DryRun` request of this service is, in the one place every operation that takes
//! the switch reads it from: the sentence such a request is refused with, and the one
//! modifier that changes WHICH checks run before that refusal.
//!
//! One concern of [`super`]'s store, in its own file: the constants and helpers here are
//! reached as `crate::state::…` exactly as every other part of it is, because the parent
//! re-exports them.

/// How KMS words `DryRunOperationException` on the wire: the request it checked would
/// have been served, and the dry-run switch is what refused it. Fixed text with no
/// variable parts.
///
/// The exception shape's own documentation — "the request was rejected because the DryRun
/// parameter was specified"
/// (`smithy_query(query="doc",shape="DryRunOperationException")`) — is API-reference prose
/// about the error class and is NOT the message a dry run is answered with, so every
/// operation that takes `DryRun` refuses with this constant instead.
///
/// One constant for the whole service, so no two operations word the same refusal
/// differently.
pub const DRY_RUN_MESSAGE: &str =
    "The request would have succeeded, but the DryRun option is set.";

/// The one `DryRunModifierType` the model declares
/// (`crate::ops::types::DRY_RUN_MODIFIER_TYPE_VALUES`), which waives the validation of the
/// ciphertext a request carries.
const DRY_RUN_MODIFIER_IGNORE_CIPHERTEXT: &str = "IGNORE_CIPHERTEXT";

/// Whether this request waived the validation of its ciphertext: `DryRunModifiers` "is an
/// optional parameter that only applies when DryRun is set to true. When set to
/// IGNORE_CIPHERTEXT, KMS performs only authorization validation without ciphertext
/// validation. This allows you to test permissions without requiring a valid ciphertext
/// blob" (`smithy_query(query="doc",shape="DecryptRequest",member="DryRunModifiers")`,
/// whose wording `ReEncryptRequest` repeats).
///
/// So an operation whose answer is `true` here examines no ciphertext at all — it neither
/// parses one, nor resolves the key one names, nor opens one — and judges the request on
/// the key the request itself names. `false` for every other request, the modifier
/// presented WITHOUT the switch included, which the sentence above says the parameter does
/// not apply to.
///
/// One reading for the whole service, so no two operations differ about when the waiver
/// applies.
pub fn waives_ciphertext_validation(dry_run: bool, modifiers: Option<&[String]>) -> bool {
    dry_run
        && modifiers.unwrap_or_default().iter().any(|modifier| {
            modifier == DRY_RUN_MODIFIER_IGNORE_CIPHERTEXT
        })
}
