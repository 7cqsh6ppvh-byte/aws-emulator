// SPDX-License-Identifier: CC0-1.0

//! The tag keys an untag call lists, judged as the keys the call REMOVES.
//!
//! `UntagResource` takes "A list of `TagKey` objects" on `tagKeys`, a `TagKeyList` whose
//! member targets `TagKey`, `@length` 1..128 (`smithy_query(query="shape",
//! shape="TagKeyList,TagKey")`). A key outside those bounds addresses no tag of any
//! resource, so the call is refused and nothing is removed.
//!
//! The REFUSAL is the validation report over the member AppSync names the removed keys in
//! ([`REMOVED_TAG_KEYS_MEMBER`]): the member's own constraints are declared on the list's
//! ELEMENT shape, which the validating walk checks per element and reports AT that element
//! (`tagKeys.<position>.member`) with the one bound it crossed, where AppSync states the
//! clause at the list member — quoting the whole list that member held and listing the
//! element shape's whole declared set
//! ([`::service_common::validation_message::element_set_requirement`], the tree's one
//! statement of an element-set clause) — so one offending list is ONE validation error
//! however many of its keys got it wrong and whichever bound each crossed.
//!
//! The judgement runs in the handler (`tagKeys` carries `skip_validation` in
//! `src/ops/types/`) for two reasons the boundary cannot serve: the clause quotes the whole
//! list, which the walk reports one element of, and the list's own `@length` MAXIMUM is not
//! enforced on this call at all — a call naming more keys than the model's `TagKeyList`
//! admits is performed, removing the keys the resource holds and ignoring the rest (see
//! `crate::ops::untag_resource`).

use super::{TAG_KEY_MAX_LEN, TAG_KEY_MIN_LEN};

/// The member AppSync states an untag call's key list in: the keys the call REMOVES, which
/// is the list its judgement is made over rather than the request member they arrived on.
pub const REMOVED_TAG_KEYS_MEMBER: &str = "removedTagKeys";

/// The report for a key list holding a key outside `TagKey`'s declared `@length`, or `None`
/// for a list whose every key is inside it — an empty list included, which holds no key to
/// refuse.
///
/// The length is counted in CHARACTERS, which is what Smithy's `@length` bounds on a
/// string. The list is quoted the way a clause quotes one — `[<element>, …]` in the order
/// the request listed the keys
/// ([`::service_common::validation::rendered_list`]) — under the ceiling one clause quotes a
/// value to ([`::service_common::validation::quoted_echo`]).
pub fn removed_tag_keys_report(keys: &[String]) -> Option<String> {
    if keys.iter().all(|key| tag_key_length_admitted(key)) {
        return None;
    }
    let elements: Vec<&str> = keys.iter().map(String::as_str).collect();
    let quoted = ::service_common::validation::quoted_echo(
        &::service_common::validation::rendered_list(&elements),
    )
    .into_owned();
    let requirements = [
        ::service_common::validation_message::requirement(
            ::aws_smithy_schema_server::constraints::ViolationKind::MaxLength(
                TAG_KEY_MAX_LEN as i64,
            ),
        ),
        ::service_common::validation_message::requirement(
            ::aws_smithy_schema_server::constraints::ViolationKind::MinLength(
                TAG_KEY_MIN_LEN as i64,
            ),
        ),
    ];
    let clause = format!(
        "Value '{quoted}' at '{REMOVED_TAG_KEYS_MEMBER}' failed to satisfy constraint: {}",
        ::service_common::validation_message::element_set_requirement(&requirements),
    );
    ::service_common::validation_message::envelope_over(&[clause])
}

/// Whether `key` is as long as a `TagKey` has to be: between [`TAG_KEY_MIN_LEN`] and
/// [`TAG_KEY_MAX_LEN`] characters, which is what `@length` counts on a string.
fn tag_key_length_admitted(key: &str) -> bool {
    (TAG_KEY_MIN_LEN..=TAG_KEY_MAX_LEN).contains(&key.chars().count())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The report a refusal states for the list `quoted`.
    fn expected(quoted: &str) -> String {
        format!(
            "1 validation error detected: Value '{quoted}' at '{REMOVED_TAG_KEYS_MEMBER}' failed \
             to satisfy constraint: Member must satisfy constraint: [Member must have length less \
             than or equal to {TAG_KEY_MAX_LEN}, Member must have length greater than or equal to \
             {TAG_KEY_MIN_LEN}]"
        )
    }

    /// `keys` as the owned list a request carries.
    fn keys(listed: &[&str]) -> Vec<String> {
        listed.iter().map(|key| (*key).to_string()).collect()
    }

    /// RULE: a key outside the element shape's declared `@length` refuses the call, with the
    /// report naming the removed-keys member, quoting the whole submitted list in the order
    /// it was listed and stating both length requirements.
    ///
    /// The rows differ along WHICH bound the key crosses (the minimum, with the empty key,
    /// and the maximum, one character past it and far past it), how many keys the list
    /// holds, and where the offending key sits among well-formed ones.
    #[test]
    fn a_key_outside_the_declared_length_states_the_removed_keys_report() {
        let one_past = "k".repeat(TAG_KEY_MAX_LEN + 1);
        let far_past = "k".repeat(TAG_KEY_MAX_LEN * 3);
        let rows: Vec<(&str, Vec<String>, String)> = vec![
            ("the empty key alone", keys(&[""]), "[]".to_string()),
            (
                "the empty key after a well-formed one",
                keys(&["stage", ""]),
                "[stage, ]".to_string(),
            ),
            (
                "a key one character past the maximum",
                keys(&[one_past.as_str()]),
                format!("[{one_past}]"),
            ),
            (
                "a key far past the maximum, before a well-formed one",
                keys(&[far_past.as_str(), "stage"]),
                format!("[{far_past}, stage]"),
            ),
            (
                "two offending keys, which are still one validation error",
                keys(&["", one_past.as_str()]),
                format!("[, {one_past}]"),
            ),
        ];
        for (case, listed, quoted) in rows {
            let report = removed_tag_keys_report(&listed);
            assert_eq!(
                report.as_deref(),
                Some(expected(&quoted).as_str()),
                "case {case:?}: expected the removed-keys report, got {report:?}"
            );
        }
    }

    /// RULE's other half: a list whose keys are all inside the declared bounds — each
    /// published bound included — is nothing to refuse, however MANY keys it names, and nor
    /// is a list naming none.
    #[test]
    fn a_key_inside_the_declared_length_is_not_refused() {
        let shortest = "k".repeat(TAG_KEY_MIN_LEN);
        let longest = "k".repeat(TAG_KEY_MAX_LEN);
        let many: Vec<String> = (0..super::super::TAGS_PER_RESOURCE + 1)
            .map(|index| format!("stage{index}"))
            .collect();
        let rows: Vec<(&str, Vec<String>)> = vec![
            ("no keys at all", Vec::new()),
            ("the shortest key the bound admits", keys(&[shortest.as_str()])),
            ("the longest key the bound admits", keys(&[longest.as_str()])),
            ("more keys than one resource can hold", many),
        ];
        for (case, listed) in rows {
            let report = removed_tag_keys_report(&listed);
            assert!(
                report.is_none(),
                "case {case:?}: expected no refusal, got {report:?}"
            );
        }
    }
}
