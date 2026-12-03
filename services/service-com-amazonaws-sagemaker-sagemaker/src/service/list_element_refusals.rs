// SPDX-License-Identifier: CC0-1.0

//! The clause a constraint broken by a LIST's ELEMENTS is stated as, and the one half of it
//! the framework's walk cannot carry: the LIST the request sent.
//!
//! ## The rule
//!
//! The framework's constraint walk reports such a violation at the ELEMENT it found it on —
//! `'<list>.<1-based position>.member'`, quoting that one element and naming only the
//! constraint that element broke — because that is where the value is. SageMaker reports it
//! at the list MEMBER: the subject is the WHOLE list that member held, rendered the way a
//! list renders and in the order the request sent it, and the requirement is the element
//! shape's own complete constraint set nested inside `Member must satisfy constraint:
//! [ … ]`. So a list with two offending entries is ONE validation error, and a caller is
//! told everything an entry has to satisfy rather than the one bound that happened to fail.
//!
//! The clause itself is [`super::validation::refusal`]'s — one rule about every list member
//! of every operation, stated where this service's whole validation dialect lives. What
//! this module owns is which LIST each clause may quote ([`quotable_lists`]), over the
//! lists the collecting walk read back out of the request
//! ([`super::refusals_stated_from_request`], the layer that has the request at all).

use std::collections::{HashMap, HashSet};

use ::service_common::validation::list_of_element;
use ::smithy_server_runtime::Violation;

/// The list each clause may quote: `submitted`, the lists the request carried rendered the
/// way AWS quotes a list-valued member (`[<entry>, <entry>]`,
/// [`::service_common::validation::submitted_lists`]), minus every one this refusal is not
/// allowed to report.
///
/// The clause's value half is the WHOLE submitted list, in the order the request sent it: it
/// is the value that member held, which is what tells a caller which list it submitted and
/// which of its entries it has to fix. The collecting walk owns the rendering and every
/// bound on it, and offers a list only when it collected that list in FULL, so a clause can
/// never quote a list the caller did not send.
///
/// A collection one of whose violations carries NO value (a `@sensitive` element, whose
/// value the validating walk withholds) is dropped here, so no clause can quote a value the
/// refusal may not report; such a clause states the member alone. BOUNDED by the violation
/// count the walk itself bounds (`::service_common::validation::MAX_VIOLATIONS`).
pub(super) fn quotable_lists(
    violations: &[Violation],
    submitted: HashMap<String, String>,
) -> HashMap<String, String> {
    let withheld: HashSet<&str> = violations
        .iter()
        .filter(|violation| violation.value.is_none())
        .filter_map(|violation| list_of_element(&violation.path))
        .collect();
    submitted
        .into_iter()
        .filter(|(collection, _)| !withheld.contains(collection.as_str()))
        .collect()
}

#[cfg(test)]
mod tests {
    use ::aws_smithy_schema_server::constraints::ViolationKind;

    use super::*;

    /// RULE: a list a clause may quote is one the collecting walk rendered in full and
    /// whose offending elements the refusal may report; a list one of whose violations
    /// carries no value at all is dropped, so no clause can quote a value the refusal
    /// withholds.
    #[test]
    fn a_list_whose_value_the_walk_withheld_is_not_quotable() {
        let element = |list: &str, value: Option<&str>| Violation {
            path: format!("{list}.1.member"),
            kind: ViolationKind::MinLength(1),
            value: value.map(str::to_string),
            sensitive: value.is_none(),
        };
        let submitted = || -> HashMap<String, String> {
            [
                ("nodeIds".to_string(), "[not-an-instance]".to_string()),
                ("tagKeys".to_string(), "[]".to_string()),
            ]
            .into_iter()
            .collect()
        };

        // Rows differ along which list the withheld value belongs to and how many lists the
        // request carried.
        let rows: [(&str, Vec<Violation>, Vec<&str>); 4] = [
            (
                "every value reported",
                vec![element("nodeIds", Some("not-an-instance"))],
                vec!["nodeIds", "tagKeys"],
            ),
            (
                "one list's value withheld",
                vec![element("nodeIds", None)],
                vec!["tagKeys"],
            ),
            (
                "the other list's value withheld",
                vec![element("tagKeys", None)],
                vec!["nodeIds"],
            ),
            (
                "both withheld",
                vec![element("nodeIds", None), element("tagKeys", None)],
                vec![],
            ),
        ];

        for (case, violations, expected) in rows {
            let quotable = quotable_lists(&violations, submitted());
            let mut quoted: Vec<&str> = quotable.keys().map(String::as_str).collect();
            quoted.sort_unstable();
            let mut expected = expected;
            expected.sort_unstable();
            assert_eq!(
                quoted, expected,
                "case {case:?}: expected the quotable lists {expected:?}, got {quoted:?}"
            );
        }
    }
}
