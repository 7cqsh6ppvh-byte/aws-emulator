// SPDX-License-Identifier: CC0-1.0

//! The CLASS the LIVE service holds a SCALAR member's value to, where the expression it
//! publishes for that member is not the one the model snapshot declares: the expression a
//! clause STATES for it, and the values the member ADMITS.
//!
//! The scalar counterpart of [`super::element_constraint_clauses`], which carries the same two
//! halves for a COLLECTION member's contents, and the reason both exist is the same: the model
//! a crate is generated from is a SNAPSHOT, and where the live validator has moved past it the
//! published expression is carried here in full.
//!
//! It is keyed on the MEMBER rather than on the model's expression, which is what
//! `super::PUBLISHED_PATTERNS` is keyed on, because the expression does not always identify
//! one shape: `DestinationName` and `LogStreamName` both declare `^[^:*]*$`, and `MetricName`
//! and `MetricNamespace` both declare `^[^:*$]*$`, while the live service publishes a
//! different expression for one of each pair. A member names its shape unambiguously here —
//! every member of this model spelled `destinationName` targets `DestinationName` and every
//! one spelled `metricNamespace` targets `MetricNamespace` — so the entry holds for every
//! operation carrying it.
//!
//! Both halves read this one table: the clause a refusal states, through
//! [`published_pattern_at`], which [`super::requirement_at`] asks before the shape-keyed
//! table; and the values the service accepts, through [`outside_published_class`], which the
//! member's own handler asks. So the expression a refusal quotes and the values a request may
//! carry cannot drift apart.

/// The published class of ONE scalar member whose live validator holds its value to an
/// expression the model does not declare.
pub(crate) struct PublishedClass {
    /// The member the class belongs to, as a violation path spells its last segment.
    pub(crate) member: &'static str,
    /// The expression the SNAPSHOT declares on that member's shape, where the boundary walk
    /// still reports a violation of it — so a clause about one is restated with the published
    /// expression ([`published_pattern_at`]) — and `None` for a member the walk no longer
    /// judges at all because the published class is not a subset of the declared one (the
    /// member carries `skip_validation`).
    pub(crate) declared: Option<&'static str>,
    /// The expression AWS states for the member, and the one the values below satisfy.
    pub(crate) published: &'static str,
    /// The `@length` bounds the live service holds the member to, which are the model's own:
    /// only the expression differs.
    pub(crate) min_length: i64,
    pub(crate) max_length: i64,
    /// Whether [`Self::published`] admits a value. Written out rather than compiled, because
    /// the published expression of one of these members is in a dialect the linear-time
    /// `regex` crate does not parse (a negative lookahead), and a class that could not be
    /// compiled would silently admit everything.
    pub(crate) admits: fn(&str) -> bool,
}

/// Every scalar member AWS publishes an expression of its own for.
pub(crate) const PUBLISHED_CLASSES: &[PublishedClass] = &[
    // `destinationName` (`DestinationName`, `@length` 1..512, `@pattern ^[^:*]*$`), reached by
    // the destination put, the destination-policy put and the destination delete — the three
    // operations that ADDRESS a destination by its name. The live expression forbids a name
    // made of whitespace alone and requires at least one character, neither of which the
    // snapshot's class says, and the recorded refusal of a delete states it: a name of spaces
    // is refused as the malformed parameter it is, before any destination is looked up.
    //
    // A member carrying a PREFIX of a name (`DescribeDestinations$DestinationNamePrefix`) is
    // not one of them, for the reason `super::LOG_NAME_MEMBERS` names no prefix member: a
    // prefix is a filter held to its own member's class, and a blank prefix matches every
    // destination rather than naming none.
    PublishedClass {
        member: "destinationName",
        declared: Some(r"^[^:*]*$"),
        published: r"(?!\s*$)[^:*]+",
        min_length: 1,
        max_length: 512,
        admits: admits_destination_name,
    },
    // `metricNamespace` (`MetricNamespace`, `@length` 0..255, `@pattern ^[^:*$]*$`), reached by
    // the `metricTransformations` entries of the metric-filter put and by the metric-filter
    // read's namespace filter. The live expression bounds only the FIRST character — a
    // namespace may not open with a colon — so it admits the `:`, `$` and `*` the snapshot's
    // class forbids anywhere, and refuses the empty namespace the snapshot's `@length(min: 0)`
    // allows. Neither class contains the other, so the member carries `skip_validation` and
    // its own handler judges it here (`crate::ops::put_metric_filter`,
    // `crate::ops::describe_metric_filters`).
    PublishedClass {
        member: "metricNamespace",
        declared: None,
        published: r"[^:].*",
        min_length: 0,
        max_length: 255,
        admits: admits_metric_namespace,
    },
];

/// Whether the published expression of a destination's name admits `value`: at least one
/// character, none of them a colon or a star, and not every one of them whitespace — the three
/// things `(?!\s*$)[^:*]+` says, over the characters a validator reads as whitespace.
fn admits_destination_name(value: &str) -> bool {
    !value.is_empty()
        && !value.contains([':', '*'])
        && !value.chars().all(is_validator_whitespace)
}

/// The characters the expression above reads as whitespace: the six a request validator's
/// `\s` holds — space, tab, line feed, vertical tab, form feed and carriage return.
fn is_validator_whitespace(character: char) -> bool {
    matches!(
        character,
        ' ' | '\t' | '\n' | '\u{0B}' | '\u{0C}' | '\r'
    )
}

/// Whether the published expression of a metric namespace admits `value`: one character that
/// is not a colon, followed by anything at all — which is what `[^:].*` says, and which leaves
/// every other character of the namespace unconstrained.
fn admits_metric_namespace(value: &str) -> bool {
    value.chars().next().is_some_and(|first| first != ':')
}

/// The entry for the member `path` names, read as the member a violation path's LAST segment
/// spells — so a member reached through a list of structures
/// (`metricTransformations.1.member.metricNamespace`) resolves to the same entry a top-level
/// one does.
fn published_class(path: &str) -> Option<&'static PublishedClass> {
    let member = path.rsplit_once('.').map_or(path, |(_outer, last)| last);
    PUBLISHED_CLASSES
        .iter()
        .find(|published| published.member == member)
}

/// The expression a clause states for a `@pattern` violation the walk reported at `path`, when
/// that member's shape publishes one of its own — and `None` for every other member, whose
/// expression is looked up by the model's own expression instead
/// (`super::PUBLISHED_PATTERNS`).
///
/// The entry answers only for the expression it says the snapshot declares: a violation of
/// ANOTHER expression at the same member is about another shape's constraint and keeps its own
/// rendering.
pub(super) fn published_pattern_at(path: &str, declared: &str) -> Option<&'static str> {
    let published = published_class(path)?;
    (published.declared == Some(declared)).then_some(published.published)
}

/// The whole refusal message for the `value` a request carried at `path`, when the class this
/// service publishes for that member does not admit it — and `None` for a value it admits, and
/// for a member this service publishes no class of its own for.
///
/// The scalar mirror of `super::element_constraint_clauses::outside_published_contents`: the
/// expression a clause STATES is the expression the service ADMITS, both read off
/// [`PUBLISHED_CLASSES`]. A handler calls this for a member whose published class is not the
/// snapshot's, and the message is the clause and envelope a refusal the boundary walk raised
/// carries ([`super::one_violation_message`]), so one rejected value reads alike whichever of
/// the two refused the request.
///
/// The constraints are asked in the order the walk reports them — the `@length` maximum, its
/// minimum, then the expression — and the first one the value fails is the one clause the
/// refusal states.
pub(crate) fn outside_published_class(path: &str, value: &str) -> Option<String> {
    let published = published_class(path)?;
    let characters = i64::try_from(value.chars().count()).unwrap_or(i64::MAX);
    let requirement = if characters > published.max_length {
        super::requirement(&::smithy_server_runtime::ViolationKind::MaxLength(
            published.max_length,
        ))?
    } else if characters < published.min_length {
        super::requirement(&::smithy_server_runtime::ViolationKind::MinLength(
            published.min_length,
        ))?
    } else if (published.admits)(value) {
        return None;
    } else {
        super::pattern_requirement(published.published)
    };
    Some(super::one_violation_message(path, &requirement))
}

#[cfg(test)]
mod tests {
    use super::{outside_published_class, published_pattern_at, PUBLISHED_CLASSES};

    /// A member this service publishes an expression for STATES that expression, and ADMITS
    /// exactly the values it describes: both halves read the one table, so a value the
    /// published class allows is served and any other is refused with that very expression.
    ///
    /// Source: the published classes themselves ([`PUBLISHED_CLASSES`]) — the rows below are
    /// values inside and outside each one.
    #[test]
    fn a_published_class_is_the_class_the_service_accepts() {
        // (the member, the values it admits, the values it refuses with the expression)
        let rows: [(&str, &[&str], &[&str]); 2] = [
            (
                "destinationName",
                &["destination", "a", "spaced name", "name\twith\ttabs"],
                // The empty name is not here: it fails the `@length` minimum first, which the
                // bound assertion below covers.
                &[" ", "   ", "\t", "\n", " \t\r\n"],
            ),
            (
                "metricNamespace",
                &["Custom/App", "a:b", "ns$1", "with*star", "/leading-slash"],
                &["", ":leading", ":"],
            ),
        ];
        for (member, admitted, refused) in rows {
            let published = PUBLISHED_CLASSES
                .iter()
                .find(|published| published.member == member)
                .unwrap_or_else(|| panic!("case {member}: the table carries an entry for it"));
            let expected = format!(
                "1 validation error detected: Value at '{member}' failed to satisfy constraint: \
                 Member must satisfy regular expression pattern: {}",
                published.published
            );
            for value in admitted {
                let outside = outside_published_class(member, value);
                assert_eq!(
                    outside, None,
                    "case {member} with {value:?}: expected the value admitted, got {outside:?}"
                );
            }
            for value in refused {
                let outside = outside_published_class(member, value);
                assert_eq!(
                    outside.as_deref(),
                    Some(expected.as_str()),
                    "case {member} with {value:?}: expected {expected:?}, got {outside:?}"
                );
            }
            // The `@length` bounds are the model's own, and a value past the maximum is
            // refused with that bound rather than with the expression.
            let past = "a".repeat(usize::try_from(published.max_length).unwrap_or(0) + 1);
            let outside = outside_published_class(member, &past);
            let bound = format!(
                "1 validation error detected: Value at '{member}' failed to satisfy constraint: \
                 Member must have length less than or equal to {}",
                published.max_length
            );
            assert_eq!(
                outside.as_deref(),
                Some(bound.as_str()),
                "case {member} past its maximum: expected {bound:?}, got {outside:?}"
            );
        }
    }

    /// The entry is found by the member a path's last segment spells, so a member nested
    /// inside a list of structures resolves to it; and a member this service publishes no
    /// class for has none.
    #[test]
    fn a_published_class_is_found_by_the_member_a_path_names() {
        let nested = "metricTransformations.1.member.metricNamespace";
        let outside = outside_published_class(nested, ":leading");
        assert!(
            outside.is_some_and(|message| message.contains(nested)),
            "case {nested:?}: a nested member resolves to its own class"
        );
        for member in ["metricName", "logStreamName", "filterNamePrefix", "notAMember"] {
            let outside = outside_published_class(member, ":anything*at:all");
            assert_eq!(
                outside, None,
                "case {member}: no class of its own, got {outside:?}"
            );
        }
    }

    /// The expression a clause states is looked up by the member AND by the expression the
    /// snapshot declares at it: another expression at the same member is about another
    /// constraint and keeps the shape-keyed rendering.
    #[test]
    fn the_stated_expression_is_keyed_on_the_member_and_the_declared_one() {
        let stated = published_pattern_at("destinationName", r"^[^:*]*$");
        assert_eq!(
            stated,
            Some(r"(?!\s*$)[^:*]+"),
            "case destinationName: expected the published expression, got {stated:?}"
        );
        // The shape the same expression is declared on elsewhere keeps its own published form.
        for (member, declared) in [
            ("logStreamName", r"^[^:*]*$"),
            ("destinationName", r"^[^:*$]*$"),
            ("metricName", r"^[^:*$]*$"),
        ] {
            let stated = published_pattern_at(member, declared);
            assert_eq!(
                stated, None,
                "case {member} with {declared:?}: expected no member-keyed expression, got \
                 {stated:?}"
            );
        }
    }
}
