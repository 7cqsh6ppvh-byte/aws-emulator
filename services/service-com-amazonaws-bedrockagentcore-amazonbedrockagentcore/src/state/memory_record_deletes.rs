// SPDX-License-Identifier: CC0-1.0

//! The DELETE side of the long-term memory record plane: the form an entry of a batch
//! delete has to state a `namespace` in, and what the batch reports for an entry that
//! states another form.
//!
//! A memory record's namespace is a path, and this surface takes one only as a WRAPPED
//! path — exactly one leading and one trailing `/` around it. An entry whose namespace is
//! stated in any other form is not a refusal of the whole call: the batch reports that
//! entry under `failedRecords`, with the form requirement as its error, and applies every
//! other entry — which is what the two per-record outcome lists in the modelled output are
//! for (source: smithy_query query="operation" operation="BatchDeleteMemoryRecords").
//!
//! The requirement belongs to THIS member. OBSERVED: a `MemoryRecordDeleteInput$namespace`
//! stated unwrapped earns that per-entry error in this operation's recorded responses,
//! while the namespaces a record is created and read under
//! (`MemoryRecordInput$namespaces`, `MemoryRecord$namespaces`) are stored and reported as
//! the caller stated them, wrapped or not — so nothing here is applied to the members of
//! another operation, whose own recordings show them taking the form their callers state.

use super::MEMORY_RECORD_STATUS_FAILED;
use crate::ops::types::MemoryRecordOutput;

/// The `errorCode` a per-record outcome carries for an entry whose `namespace` is stated in
/// a form this surface does not take.
///
/// `MemoryRecordOutput$errorCode` is an integer ("The error code returned when the memory
/// record operation fails", source: smithy_query query="doc" shape="MemoryRecordOutput"
/// member="errorCode"), and the condition it reports is a value the request stated that the
/// service does not accept — the `ValidationException` class, HTTP 400 — so the per-record
/// code is that status.
pub const MEMORY_RECORD_NAMESPACE_FORM_ERROR_CODE: i32 = 400;

/// Whether `namespace` is stated in the form this surface takes: a path WRAPPED in exactly
/// one leading and one trailing `/`.
///
/// `/ledger/` is that form; `ledger`, `/ledger`, `ledger/`, `//ledger/` and `/ledger//` are
/// not, and neither is a lone `/`, which carries no path between its ends. The form is the
/// WRAPPING only: what sits between the two ends is the caller's path, so a separator
/// inside it is deliberately none of this predicate's business.
#[must_use]
pub fn is_wrapped_namespace(namespace: &str) -> bool {
    namespace.len() >= 2
        && namespace.starts_with('/')
        && namespace.ends_with('/')
        && !namespace.starts_with("//")
        && !namespace.ends_with("//")
}

/// How this surface words an entry whose `namespace` is stated in another form: the
/// namespace THE ENTRY stated, quoted, and the form to state it in.
///
/// The namespace is the sentence's only variable part — it is what the client has to change
/// — and it is the value as the entry spelled it rather than a form the service derived.
#[must_use]
pub fn namespace_form_error_message(namespace: &str) -> String {
    format!("namespace '{namespace}' is not normalized. Use one leading and one trailing '/'.")
}

/// The per-record outcome a batch reports for an entry whose `namespace` is stated in a form
/// this surface does not take.
///
/// The outcome carries the id the ENTRY named, as every per-record outcome does: that is how
/// a client tells which of the entries it listed was refused.
#[must_use]
pub fn memory_record_namespace_form_outcome(
    memory_record_id: &str,
    namespace: &str,
) -> MemoryRecordOutput {
    MemoryRecordOutput {
        memory_record_id: memory_record_id.to_string(),
        status: MEMORY_RECORD_STATUS_FAILED.to_string(),
        // `requestIdentifier` is "the client-provided identifier that was used to track this
        // record operation", and a delete entry carries no such member at all (source:
        // smithy_query query="shape" shape="MemoryRecordDeleteInput"), so no outcome of a
        // delete is tracked by one.
        request_identifier: None,
        error_code: Some(MEMORY_RECORD_NAMESPACE_FORM_ERROR_CODE),
        error_message: Some(namespace_form_error_message(namespace)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The form this surface takes is a path wrapped in exactly one leading and one
    /// trailing `/`; every other form of the same path is not it.
    #[test]
    fn only_a_singly_wrapped_path_is_the_form_this_surface_takes() {
        // (case, the namespace, whether it is the form this surface takes)
        let rows = [
            ("a wrapped single segment", "/ledger/", true),
            ("a wrapped multi-segment path", "/support/facts/actor-1/", true),
            ("a wrapped wildcard", "/support/facts/*/", true),
            ("the shortest wrapped path", "/a/", true),
            ("no wrapping at all", "ledger", false),
            ("a leading slash only", "/ledger", false),
            ("a trailing slash only", "ledger/", false),
            ("two leading slashes", "//ledger/", false),
            ("two trailing slashes", "/ledger//", false),
            ("a lone slash, no path between its ends", "/", false),
            ("two slashes and nothing between them", "//", false),
        ];
        for (case, namespace, expected) in rows {
            let wrapped = is_wrapped_namespace(namespace);
            assert_eq!(
                wrapped, expected,
                "case {case:?}: expected is_wrapped_namespace({namespace:?}) to be {expected}, \
                 got {wrapped}"
            );
        }
    }

    /// The outcome quotes the namespace the entry stated and keeps the id it named.
    #[test]
    fn the_outcome_quotes_the_namespace_the_entry_stated() {
        let outcome = memory_record_namespace_form_outcome("mem-0001", "ledger");
        assert_eq!(
            outcome.error_message.as_deref(),
            Some("namespace 'ledger' is not normalized. Use one leading and one trailing '/'."),
            "expected the form requirement over the stated namespace, got {:?}",
            outcome.error_message
        );
        assert_eq!(
            outcome.memory_record_id, "mem-0001",
            "expected the id the entry named, got {:?}",
            outcome.memory_record_id
        );
        assert_eq!(
            outcome.error_code,
            Some(400),
            "expected the refused-value status, got {:?}",
            outcome.error_code
        );
    }
}
