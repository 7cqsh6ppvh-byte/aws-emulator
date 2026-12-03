// SPDX-License-Identifier: CC0-1.0

//! The element constraint set this service PUBLISHES for a collection member — the set a
//! clause states for it, and the set the service admits at it — for the one member whose LIVE
//! validator holds its elements to something the model does not declare.
//!
//! Its sibling [`super::element_constraints`] reads a collection member's set off the MODEL,
//! which is what every other member of this service is judged by and stated with. This half
//! is the collection counterpart of `super::PUBLISHED_ENUM_SETS`: the model a crate is
//! generated from is a SNAPSHOT, and where the live service's own validator has moved past it
//! the published set is carried here in full, because the member is marked `skip_validation`
//! and its schema no longer holds the constraints the shared reading would find.
//!
//! Both halves of that set are this one table's ([`PUBLISHED_CONTENTS`]): the set a refusal
//! STATES, through [`published_contents`], which the clause renderer consults before the
//! model's reading, and the set the service ADMITS, through
//! [`outside_published_contents`], which the member's own handler asks because the boundary
//! walk judges it by nothing. So the values a clause lists and the values a request may carry
//! cannot drift apart.

use ::smithy_server_runtime::ViolationKind;

/// The published constraint set of ONE collection member whose contents the LIVE service holds
/// to something the model does not declare.
pub(super) struct PublishedContents {
    /// The collection member the set belongs to, as a violation path spells it.
    pub(super) member: &'static str,
    /// The `@length` maximum and minimum every element is held to.
    pub(super) max_length: i64,
    pub(super) min_length: i64,
    /// The expression every element has to satisfy, as the clause states it.
    pub(super) pattern: &'static str,
}

/// Every collection member AWS publishes a set of its own for.
///
/// `fieldIndexNames` (`ListLogGroups`, `FieldIndexNames` of `FieldIndexName`): the live
/// field-index validator admits a WIDER character class than the model declares — every
/// letter, mark, number, punctuation, symbol and space separator, where the model declares
/// `^[\.\-_/#A-Za-z0-9]+$` — and states that class in the constraint set of the member's
/// elements, which is what the recorded log-group listings show: one naming a field index
/// outside the model's class is SERVED, and one outside the published class is refused with
/// the set below. The two bounds are the model's own (`@length` 1..512). The expression cannot
/// be keyed on the model's, the way an unanchored published form is
/// (`super::PUBLISHED_PATTERNS`), because `FieldIndexName` and `LogGroupName` declare the one
/// expression and their published forms differ.
pub(super) const PUBLISHED_CONTENTS: &[PublishedContents] = &[PublishedContents {
    member: "fieldIndexNames",
    max_length: 512,
    min_length: 1,
    pattern: r"[\p{L}\p{M}\p{N}\p{P}\p{S}\p{Zs}]+",
}];

/// The set AWS publishes for `member`'s contents, in the order a clause states it — the two
/// `@length` bounds, then the expression — or `None` for a member it publishes none for, whose
/// set is the model's ([`super::element_constraints`]).
pub(super) fn published_contents(member: &str) -> Option<Vec<ViolationKind>> {
    let published = PUBLISHED_CONTENTS
        .iter()
        .find(|published| published.member == member)?;
    Some(vec![
        ViolationKind::MaxLength(published.max_length),
        ViolationKind::MinLength(published.min_length),
        ViolationKind::Pattern(published.pattern.to_string()),
    ])
}

/// The whole refusal message for the `values` a request carried at the collection member
/// `collection`, when the set this service PUBLISHES for that member's contents does not admit
/// one of them — and `None` for values it admits, and for a member this service publishes no
/// set of its own for.
///
/// The collection mirror of `super::outside_published_enum_set`: the set a clause STATES is
/// the set the service ADMITS, both read off the one table ([`PUBLISHED_CONTENTS`]). A handler
/// calls this for a collection member carrying `skip_validation` — one whose published set is
/// not the model's, so the boundary walk would refuse a value the live service takes — and the
/// message is the clause and envelope a refusal the walk raised carries, so one rejected
/// element reads alike whichever of the two refused the request.
pub(crate) fn outside_published_contents(collection: &str, values: &[String]) -> Option<String> {
    let published = published_contents(collection)?;
    if values
        .iter()
        .all(|value| published.iter().all(|kind| admits(kind, value)))
    {
        return None;
    }
    let requirement = super::element_constraints::element_set_requirement_at(None, collection)?;
    let clause = super::clause_at(collection, &requirement);
    ::service_common::validation_message::envelope_over(::std::slice::from_ref(&clause))
}

/// Each published expression compiled ONCE, anchored over the whole value, in
/// [`PUBLISHED_CONTENTS`]' own order — so judging a collection's elements against one costs a
/// match per element rather than a compile. `None` for an entry whose expression does not
/// compile.
static PUBLISHED_MATCHERS: ::std::sync::LazyLock<Vec<Option<::regex::Regex>>> =
    ::std::sync::LazyLock::new(|| {
        PUBLISHED_CONTENTS
            .iter()
            .map(|published| ::regex::Regex::new(&format!("^(?:{})$", published.pattern)).ok())
            .collect()
    });

/// The compiled matcher for a published `expression`, or `None` when this service publishes no
/// entry carrying it.
fn published_matcher(expression: &str) -> Option<&'static ::regex::Regex> {
    let at = PUBLISHED_CONTENTS
        .iter()
        .position(|published| published.pattern == expression)?;
    PUBLISHED_MATCHERS.get(at)?.as_ref()
}

/// Whether one published constraint admits `value`.
///
/// `true` for a constraint class a collection of strings cannot carry, and for an expression no
/// compiled matcher is known for: this answers which values are ADMITTED, so anything it cannot
/// judge is admitted rather than refused on a reading of its own.
///
/// The constraints are asked in the order a clause states them — the `@length` bounds before
/// the expression — and the first one a value fails ends the question, so a value past the
/// maximum never reaches the matcher. The matcher itself is the linear-time `regex` crate over
/// an expression this crate writes and compiles once ([`PUBLISHED_MATCHERS`]); nothing of the
/// request is compiled.
fn admits(kind: &ViolationKind, value: &str) -> bool {
    let characters = i64::try_from(value.chars().count()).unwrap_or(i64::MAX);
    match kind {
        ViolationKind::MaxLength(max) => characters <= *max,
        ViolationKind::MinLength(min) => characters >= *min,
        ViolationKind::Pattern(expression) => {
            published_matcher(expression).is_none_or(|compiled| compiled.is_match(value))
        }
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::{outside_published_contents, PUBLISHED_CONTENTS};

    /// A member AWS publishes a set of its own for states that set, and ADMITS exactly the
    /// values it lists: the two halves read the one table, so a value the clause's bounds and
    /// expression allow is served and any other is refused with that very clause.
    ///
    /// Source: the published set itself ([`PUBLISHED_CONTENTS`]) — the rows below are values
    /// inside and outside each of its three constraints.
    #[test]
    fn a_published_contents_set_is_the_set_the_service_accepts() {
        for published in PUBLISHED_CONTENTS {
            let member = published.member;
            let expected = format!(
                "1 validation error detected: Value at '{member}' failed to satisfy \
                 constraint: Member must satisfy constraint: [Member must have length less \
                 than or equal to {max}, Member must have length greater than or equal to \
                 {min}, Member must satisfy regular expression pattern: {pattern}]",
                max = published.max_length,
                min = published.min_length,
                pattern = published.pattern,
            );
            // Admitted: a field index name of letters, and one carrying a space, a dot, an at
            // sign and a non-ASCII letter, which the model's class does not hold.
            for admitted in [
                vec!["level".to_string()],
                vec!["@message.detail".to_string(), "caf\u{e9} level".to_string()],
                vec!["a".repeat(usize::try_from(published.max_length).unwrap_or(0))],
            ] {
                let refused = outside_published_contents(member, &admitted);
                assert_eq!(
                    refused, None,
                    "case {member} with {admitted:?}: expected the values admitted, got \
                     {refused:?}"
                );
            }
            // Refused with that very set: one past the maximum, one below the minimum, and a
            // value carrying a character outside the published class (a control character).
            for outside in [
                vec!["a".repeat(usize::try_from(published.max_length).unwrap_or(0) + 1)],
                vec![String::new()],
                vec!["level".to_string(), "tab\there".to_string()],
            ] {
                let refused = outside_published_contents(member, &outside);
                assert_eq!(
                    refused.as_deref(),
                    Some(expected.as_str()),
                    "case {member} with {outside:?}: expected {expected:?}, got {refused:?}"
                );
            }
        }
    }
}
