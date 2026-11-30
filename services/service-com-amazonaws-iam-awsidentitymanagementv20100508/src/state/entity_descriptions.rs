// SPDX-License-Identifier: CC0-1.0

//! The one spelling a record keeps for an entity's DESCRIPTION.
//!
//! A description is free text an account writes about one of its own entities, and every
//! member carrying one is published with a length whose floor is zero (`policyDescriptionType`
//! and `roleDescriptionType`, `smithy_query(query="shape",
//! shape="policyDescriptionType,roleDescriptionType")`). A floor of zero makes the EMPTY
//! STRING a legal value of the member rather than a way of supplying none, so for an entity
//! whose description can be REPLACED a description spelled as the empty string is a
//! description the record HOLDS, and every reader of the entity reports the member as that
//! empty text. Only a request carrying no member at all leaves such an entity undescribed,
//! and only then does a read omit the member.
//!
//! That matters on the wire rather than only in the store: in the awsQuery/XML protocol an
//! absent member and one serialized as an empty element decode differently, so a client that
//! reads a description back after CLEARING it — a write of the empty string is what clears one
//! — sees the empty text it wrote, where a missing member is an unwrap at the SDK boundary
//! instead. It is the reading this crate takes of a SET member an entity holds nothing in
//! ([`super::reported_entities`]): what the record holds is reported, and an empty value is
//! something held rather than nothing at all.
//!
//! An IMMUTABLE description is the other reading, and it is the same one seen from the other
//! side: where the description is "assigned" once and "cannot be changed"
//! ([`held_policy_description`]), no later write can clear it, so empty text is not a value a
//! read has to tell from none — it IS none, and the member a read reports is the signal that
//! a description was set at all.
//!
//! Every writer of a described entity goes through one of the two readings, so the create's
//! own response and every later read of the record agree about what the entity is described
//! by.

/// The description a record holds for text a request supplied: the text itself, the empty
/// string included, and NONE only where the request carried no description member at all.
///
/// Text is held exactly as the request wrote it — spaces, line breaks, and no characters at
/// all — because the member's published length admits every one of them and nothing published
/// says IAM rewrites the text it was given.
#[must_use]
pub fn held_description(supplied: Option<String>) -> Option<String> {
    supplied
}

/// The description a MANAGED POLICY's record holds for text its create supplied: the text
/// itself, and NONE for a create that carried no description member — or carried one with no
/// text in it.
///
/// A managed policy is described by the text its create gave it: "a friendly description of
/// the policy … the policy description is immutable. After a value is assigned, it cannot be
/// changed" (`CreatePolicy$Description`). An IMMUTABLE member is assigned once, so the empty
/// string is not an assignment a later call could tell from none: nothing in the account's
/// record of the policy describes it either way, which is why the member a read of the policy
/// reports is the one signal that a description was ever set — "this element is included in
/// the response to the GetPolicy operation" (`Policy$Description`) — and a policy created
/// with no text in it has none to include.
///
/// That is the DESCRIBED entity whose description cannot be replaced; a role's can, and its
/// own reading keeps the empty string a write left behind ([`held_description`], the reading
/// `UpdateRoleDescription` and `UpdateRole` write through), because clearing a description is
/// a write a later read of the role reports.
#[must_use]
pub fn held_policy_description(supplied: Option<String>) -> Option<String> {
    held_description(supplied).filter(|text| !text.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: a description is held exactly as the request supplied it, the empty string
    /// included, and none at all only where the request carried no member.
    #[test]
    fn a_description_is_held_exactly_as_the_request_supplied_it() {
        // The rows differ along what the rule generalises over: how the request spells what
        // it supplied — no member, the empty string, one character, a sentence, and text made
        // only of blank characters.
        let rows: [(&str, Option<&str>, Option<&str>); 6] = [
            ("no description member at all", None, None),
            ("the empty description", Some(""), Some("")),
            ("a single character", Some("x"), Some("x")),
            (
                "a sentence",
                Some("Grants access to production tables."),
                Some("Grants access to production tables."),
            ),
            ("a single space", Some(" "), Some(" ")),
            ("a line break and a tab", Some("\n\t"), Some("\n\t")),
        ];

        for (case, supplied, expected) in rows {
            let held = held_description(supplied.map(str::to_string));
            assert_eq!(
                held.as_deref(),
                expected,
                "case {case:?}: expected {expected:?} to be held, got {held:?}"
            );
        }
    }

    /// RULE: an immutable description is held only as text — a request supplying none, and one
    /// supplying no text at all, both leave the entity undescribed.
    #[test]
    fn an_immutable_description_is_held_only_as_text() {
        // The rows differ along what the rule generalises over: how the request spells what it
        // supplied — no member, the empty string, one character, a sentence, text made only of
        // blank characters, and the longest text the member admits
        // (`policyDescriptionType` @length 0..1000).
        let longest = "d".repeat(1000);
        let rows: [(&str, Option<&str>, Option<&str>); 7] = [
            ("no description member at all", None, None),
            ("the empty description", Some(""), None),
            ("a single character", Some("x"), Some("x")),
            (
                "a sentence",
                Some("Grants access to production DynamoDB tables."),
                Some("Grants access to production DynamoDB tables."),
            ),
            ("a single space, which is text", Some(" "), Some(" ")),
            ("a line break and a tab", Some("\n\t"), Some("\n\t")),
            (
                "the longest text the member admits",
                Some(longest.as_str()),
                Some(longest.as_str()),
            ),
        ];

        for (case, supplied, expected) in rows {
            let held = held_policy_description(supplied.map(str::to_string));
            assert_eq!(
                held.as_deref(),
                expected,
                "case {case:?}: expected {expected:?} to be held, got {held:?}"
            );
        }
    }
}
