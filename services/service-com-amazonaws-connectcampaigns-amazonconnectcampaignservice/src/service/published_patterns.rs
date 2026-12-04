// SPDX-License-Identifier: CC0-1.0

//! The expression a constraint clause of this service QUOTES for a member, where what this
//! service publishes for that member's shape is not a rendering of the model's `@pattern`
//! literal.
//!
//! ## The rule
//!
//! A clause about a value outside its member's `@pattern` quotes the expression the SERVICE
//! publishes for that member's shape — what a caller lifts out of the message and compiles
//! locally is the grammar the service advertises, not the model's spelling of it. For almost
//! every shape of this model the two agree up to the whole-value anchors the model wraps a
//! full-match expression in, and the published text is the model's own less that pair
//! ([`::service_common::validation::unanchored`], the tree-wide reading of those anchors).
//! For a shape whose published text differs in more than that pair — a character class
//! written in another order, an escape the published form does not carry, a quantifier that
//! is not the model's — the published text cannot be computed from the model at all: it is
//! reference data about the SHAPE, kept here in [`PUBLISHED_PATTERNS`] and keyed by the
//! expression the model declares, so it holds for every member that targets a shape declared
//! with that expression — in any operation, in whatever binding carried the value, and
//! wherever the member is nested.
//!
//! The CHECK is always the model's expression as written, run by the framework's own
//! constraint walk: this module changes what a refusal QUOTES and never which values are
//! refused.
//!
//! ## Where it is applied
//!
//! Through [`super::EmulatedService`]'s one `override_refusal`, which is the single path
//! every boundary constraint refusal of this service is worded on, so one rendering serves
//! every member whatever binding carried its value.

/// The expressions this service publishes where they differ from the model's spelling of the
/// same `@pattern`, keyed by that spelling.
///
/// One row, the grammar this service's identifier shapes are declared with:
///
/// * `^[a-zA-Z0-9_\-.]*$` — declared by `InstanceId`
///   (`smithy_query(query="shape",shape="InstanceId")`, `@length` 0..256), the shape every
///   `connectInstanceId` of this service targets, and by `ClientToken`
///   (`smithy_query(query="shape",shape="ClientToken")`), the token a dial request carries.
///   The recorded refusal of a `StartInstanceOnboardingJob$connectInstanceId` outside it
///   quotes `[-_.a-zA-Z0-9]+`: the same character set with the hyphen written first and
///   unescaped, with no whole-value anchors, and with the quantifier that demands a
///   character. None of those three differences is a rendering of the model's text, so the
///   published form is carried verbatim.
///
/// Every expression this table does not name is published as the model declares it less the
/// whole-value pair, which is what this service's other recorded pattern refusals quote.
const PUBLISHED_PATTERNS: &[(&str, &str)] = &[(r"^[a-zA-Z0-9_\-.]*$", "[-_.a-zA-Z0-9]+")];

/// The expression a `@pattern` clause quotes for the modelled `declared`: the text this
/// service publishes for the shape where [`PUBLISHED_PATTERNS`] names one, and otherwise the
/// model's own text without the whole-value anchors.
#[must_use]
pub fn published_pattern(declared: &str) -> String {
    PUBLISHED_PATTERNS
        .iter()
        .find_map(|(modelled, published)| (*modelled == declared).then_some((*published).to_string()))
        .unwrap_or_else(|| ::service_common::validation::unanchored(declared))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: a clause quotes the expression the service publishes for the member's shape —
    /// the table's text for a shape whose published grammar is not the model's, and the
    /// model's own text less the whole-value pair for every other.
    #[test]
    fn a_clause_quotes_the_published_expression() {
        // (case, the model's expression, what a clause quotes). The expressions are this
        // model's own (`smithy_query(query="shape",shape="InstanceId,ClientToken,CampaignId,\
        // Arn,TagKey")`), plus an expression anchored at neither end.
        let rows: [(&str, &str, &str); 5] = [
            (
                "the identifier grammar, published in the service's own spelling",
                r"^[a-zA-Z0-9_\-.]*$",
                "[-_.a-zA-Z0-9]+",
            ),
            (
                "a campaign id, published as the model declares it less the pair",
                r"^[\S]*$",
                r"[\S]*",
            ),
            ("an ARN, published less the pair", r"^arn:.*$", "arn:.*"),
            (
                "a tag key, published less the pair",
                r"^(?!aws:)[a-zA-Z+-=._:/]+$",
                r"(?!aws:)[a-zA-Z+-=._:/]+",
            ),
            (
                "an expression the model anchors at neither end",
                r"\S",
                r"\S",
            ),
        ];
        for (case, declared, expected) in rows {
            let published = published_pattern(declared);
            assert_eq!(
                published, expected,
                "case {case:?}: expected {expected:?}, got {published:?}"
            );
        }
    }
}
