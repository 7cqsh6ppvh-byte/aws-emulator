// SPDX-License-Identifier: CC0-1.0

//! How this service refuses a request that names NONE of a set of alternative members.
//!
//! # The rule
//!
//! An operation whose input must carry at least one of several alternative members — the
//! technology an import task's device-creation information is given in — refuses a request
//! carrying none of them with ONE clause naming the whole set, rather than with the null
//! clause of the one member the shipped model marks `@required`:
//!
//! ```text
//! Value '<A>/<B>' failed to satisfy constraint: Member must have atleast one non null value of <A> or <B>
//! ```
//!
//! The clause names no member PATH, because the requirement holds over the set rather than at
//! one position, and its value half is the set itself rather than anything the request
//! submitted — so it reads the same on both of this service's stacks, exactly as the clause
//! for an absent member does ([`super::refusal_wording`]).
//!
//! # Why the set is wider than the model
//!
//! The shipped model declares one technology member on each import-task start and marks it
//! `@required` (`smithy_query(query="operation",
//! operation="StartWirelessDeviceImportTask,StartSingleWirelessDeviceImportTask")`:
//! `Sidewalk`, required, targeting the start-import info). The service accepts either
//! technology's import information and states both in the refusal, so the set this file
//! carries is the published one and the shipped `@required` member is how the boundary
//! validator comes to raise the refusal at all.
//!
//! The ENVELOPE is not spelled here — one clause is wrapped by the shared layer that wraps
//! every refusal of this service (`service_common::validation_message::envelope_over`), so a
//! refusal stating this clause counts its errors the way every other refusal does.

use aws_smithy_schema_server::constraints::{Violation, ViolationKind};
use service_common::validation_message;

/// One operation whose input requires at least one of a set of alternative members.
#[derive(Debug, Clone, Copy)]
pub struct AlternativeMembers {
    /// The operation, as the routing table names it.
    pub operation: &'static str,
    /// The member path the boundary validator reports absent — the one member the shipped
    /// model marks `@required`, in the lowerCamel spelling the validating walk uses.
    pub modelled_path: &'static str,
    /// The alternatives the refusal names, as the service spells them.
    pub stated: &'static [&'static str],
}

/// The technologies an import task's device-creation information may be given in, as the
/// service names them in this refusal.
pub const IMPORT_TASK_TECHNOLOGIES: &[&str] = &["Sidewalk", "LoRaWAN"];

/// Every operation that refuses a request naming none of its alternatives this way: the two
/// import-task starts, which carry the same member set (see the module header for the
/// `smithy_query` call).
pub const ALTERNATIVE_MEMBER_SETS: &[AlternativeMembers] = &[
    AlternativeMembers {
        operation: "StartWirelessDeviceImportTask",
        modelled_path: "sidewalk",
        stated: IMPORT_TASK_TECHNOLOGIES,
    },
    AlternativeMembers {
        operation: "StartSingleWirelessDeviceImportTask",
        modelled_path: "sidewalk",
        stated: IMPORT_TASK_TECHNOLOGIES,
    },
];

/// The clause this service states for a request naming none of `stated`.
#[must_use]
pub fn clause(stated: &[&str]) -> String {
    format!(
        "Value '{}' failed to satisfy constraint: Member must have atleast one non null value \
         of {}",
        stated.join("/"),
        stated.join(" or ")
    )
}

/// The whole message this service states when `violations` report nothing but the absence of
/// `operation`'s alternative members, and `None` for every other refusal.
///
/// `None` unless EVERY violation is that one absence, so a refusal that is even partly about
/// another member or another constraint keeps the clause-per-violation report the shared
/// layer builds: a message half in one voice and half in the other would state neither.
#[must_use]
pub fn refusal_message(operation: Option<&str>, violations: &[Violation]) -> Option<String> {
    let operation = operation?;
    let row = ALTERNATIVE_MEMBER_SETS
        .iter()
        .find(|row| row.operation == operation)?;
    if violations.is_empty() {
        return None;
    }
    let names_the_set = violations.iter().all(|violation| {
        violation.path == row.modelled_path
            && matches!(violation.kind, ViolationKind::MissingRequiredMember)
    });
    if !names_the_set {
        return None;
    }
    let clause = clause(row.stated);
    // TOTAL: one clause is always an envelope, so the shared layer cannot decline it; a
    // refusal must have a sentence, so this falls back to the clause rather than to none.
    Some(
        validation_message::envelope_over(std::slice::from_ref(&clause)).unwrap_or(clause),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One violation at `path`.
    fn violation(path: &str, kind: ViolationKind) -> Violation {
        Violation {
            path: path.to_string(),
            kind,
            value: None,
            sensitive: false,
        }
    }

    /// RULE: a request naming none of an operation's alternative members is refused with one
    /// clause naming the whole set — asserted for every operation that carries one.
    #[test]
    fn a_request_naming_none_of_the_set_is_refused_with_the_set() {
        for row in ALTERNATIVE_MEMBER_SETS {
            let violations = vec![violation(
                row.modelled_path,
                ViolationKind::MissingRequiredMember,
            )];
            let stated = refusal_message(Some(row.operation), &violations)
                .unwrap_or_else(|| panic!("case {:?}: expected the set stated", row.operation));
            assert_eq!(
                stated,
                "1 validation error detected: Value 'Sidewalk/LoRaWAN' failed to satisfy \
                 constraint: Member must have atleast one non null value of Sidewalk or LoRaWAN",
                "case {:?}: expected the one sentence for the member set, got {stated:?}",
                row.operation
            );
        }
    }

    /// Nothing to state: another operation, another member of the same operation, another
    /// constraint class on the same member, a refusal holding a second violation, and a
    /// refusal raised with no operation in scope.
    #[test]
    fn another_refusal_keeps_the_clause_per_violation_report() {
        let import = "StartWirelessDeviceImportTask";
        // (case, the operation served, the violations)
        let rows: &[(&str, Option<&str>, Vec<Violation>)] = &[
            (
                "another operation's absent required member",
                Some("CreateWirelessGateway"),
                vec![violation("loRaWAN", ViolationKind::MissingRequiredMember)],
            ),
            (
                "another member of the same operation",
                Some(import),
                vec![violation(
                    "destinationName",
                    ViolationKind::MissingRequiredMember,
                )],
            ),
            (
                "another constraint class on the member itself",
                Some(import),
                vec![violation(
                    "sidewalk",
                    ViolationKind::Pattern("^a$".to_string()),
                )],
            ),
            (
                "the absence beside another violation",
                Some(import),
                vec![
                    violation("sidewalk", ViolationKind::MissingRequiredMember),
                    violation("destinationName", ViolationKind::MinLength(1)),
                ],
            ),
            (
                "no operation in scope",
                None,
                vec![violation("sidewalk", ViolationKind::MissingRequiredMember)],
            ),
            ("no violation at all", Some(import), vec![]),
        ];

        for (case, operation, violations) in rows {
            assert!(
                refusal_message(*operation, violations).is_none(),
                "case {case:?}: expected the clause-per-violation report"
            );
        }
    }
}
