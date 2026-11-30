// SPDX-License-Identifier: CC0-1.0

//! The TEXT a user-defined resource tag may carry, and the refusal of a tag
//! outside it.
//!
//! Every tag this service's generic tagging surface takes is a key/value pair
//! whose text the model bounds: `Tag$Key` targets `TagKeyString`
//! (`@length` 1..128) and `Tag$Value` targets `TagValueString`
//! (`@length` 0..256), both under one `@pattern`
//! (`^([\p{L}\p{Z}\p{N}_.:/=+\-@]*)$` — Unicode letters, separators and digits
//! plus `_ . : / = + - @`), per
//! `smithy_query(query="shape",shape="Tag,TagKeyString,TagValueString")`. That
//! is the same class the published tag restrictions state for Amazon S3's own
//! tagging, so the character reading here is the ONE reading the bucket store
//! already owns ([`::service_com_amazonaws_s3_amazons3::state::tag_text_is_allowed`])
//! rather than a second spelling of it: a bucket's tag set is written through
//! both APIs, and a key one of them refuses cannot be a key the other stores.
//!
//! A pair outside those rules is not a shape mistake stated in the framework's
//! validation vocabulary: it is the invalid tag S3 publishes a code of its own
//! for, so it is refused with [`INVALID_TAG_CODE`] at [`INVALID_TAG_STATUS`] and
//! the fixed sentence [`INVALID_TAG_MESSAGE`] — which names the character class
//! and both length limits and echoes no value of the request — and nothing is
//! written. This is why the two members' constraints come OFF the request
//! boundary on the shared `Tag` shape (`skip_validation` in
//! `src/ops/types/shared_types.rs`) and the text is read here instead: the
//! boundary's own refusal restates the pattern back to the caller under a code no
//! S3 client branches on.
//!
//! Every operation that takes a `Tag` reads its tags through [`check`] before it
//! writes anything: the generic tagging surface
//! ([`crate::state::change_resource_tags`]) and the five creates that record a
//! tag set with the resource they create. The OTHER two tag shapes of this
//! service — `S3Tag` on a Batch Operations job and `StorageLensTag` on a Storage
//! Lens configuration — keep their modelled constraints at the boundary and
//! their own surfaces' refusals, which this module does not touch.

use crate::ops::types::Tag;

/// The wire `<Code>` a client branches on for a tag this surface will not take:
/// "InvalidTag - The tag provided was not a valid tag. This error can occur if
/// the tag did not pass input validation", the code the S3 tagging error list
/// publishes — the same one Amazon S3's own tagging operations answer
/// ([`::service_com_amazonaws_s3_amazons3::state::INVALID_TAG_CODE`]).
pub const INVALID_TAG_CODE: &str = "InvalidTag";

/// The HTTP status of an [`INVALID_TAG_CODE`] refusal: the caller's request is
/// the thing to fix, so it is a 400 like every other refusal of a value this
/// service will not take.
pub const INVALID_TAG_STATUS: u16 = 400;

/// The message of an [`INVALID_TAG_CODE`] refusal.
///
/// Fixed text, including the character class and both limits: the sentence
/// states the RULE a tag has to satisfy and echoes neither the key nor the value
/// the request carried, so a client reads one sentence for every tag this
/// surface will not take. [`MAX_TAG_KEY_CHARS`] and [`MAX_TAG_VALUE_CHARS`] are
/// the two limits it spells, which `the_message_states_both_published_limits`
/// pins.
pub const INVALID_TAG_MESSAGE: &str = "This request contains a tag key or value that isn't \
     valid. Valid characters include the following: [a-zA-Z+-=._:/]. Tag keys can contain up \
     to 128 characters. Tag values can contain up to 256 characters.";

/// The most characters a tag KEY carries, and the fewest.
///
/// `TagKeyString` is `@length` 1..128, which is also the bound the published tag
/// restrictions state ("A tag key can be up to 128 Unicode characters in
/// length", `Tag$Key`) — so the key bound is the bucket store's own
/// ([`::service_com_amazonaws_s3_amazons3::state::MAX_TAG_KEY_CHARS`]) rather
/// than a second copy of the number.
pub const MAX_TAG_KEY_CHARS: usize =
    ::service_com_amazonaws_s3_amazons3::state::MAX_TAG_KEY_CHARS;

/// The most characters a tag VALUE carries: `TagValueString` is `@length`
/// 0..256, the same bound the published restrictions state ("A tag value can be
/// up to 256 Unicode characters in length", `Tag$Value`), so it too is read from
/// the one place the published limits live.
pub const MAX_TAG_VALUE_CHARS: usize =
    ::service_com_amazonaws_s3_amazons3::state::MAX_TAG_VALUE_CHARS;

// The modelled bounds and the published ones are the same numbers, and the
// sentence above spells them, so a change to either end has to be made here.
const _: () = assert!(
    MAX_TAG_KEY_CHARS == 128 && MAX_TAG_VALUE_CHARS == 256,
    "the invalid-tag sentence spells the key and value length limits"
);

/// [`INVALID_TAG_CODE`]: the request carries a tag whose key or value is not one
/// this surface stores.
pub fn invalid_tag<E>() -> crate::scaffolded::Scaffolded<E> {
    crate::scaffolded::Scaffolded::service_failure(
        INVALID_TAG_CODE,
        INVALID_TAG_STATUS,
        INVALID_TAG_MESSAGE.to_string(),
    )
}

/// Whether `text` is a tag key this surface stores: between one and
/// [`MAX_TAG_KEY_CHARS`] characters, all of them in the class a tag's text is
/// written in.
///
/// Counted in CHARACTERS and not bytes, because the limit the model and the
/// published restrictions state is a count of Unicode characters — a key written
/// in a multi-byte script is as long as the characters in it.
pub fn tag_key_is_valid(text: &str) -> bool {
    let chars = text.chars().count();
    (1..=MAX_TAG_KEY_CHARS).contains(&chars)
        && ::service_com_amazonaws_s3_amazons3::state::tag_text_is_allowed(text)
}

/// Whether `text` is a tag value this surface stores: at most
/// [`MAX_TAG_VALUE_CHARS`] characters, all of them in that same class. A value
/// may be empty, which the modelled minimum of zero says.
pub fn tag_value_is_valid(text: &str) -> bool {
    text.chars().count() <= MAX_TAG_VALUE_CHARS
        && ::service_com_amazonaws_s3_amazons3::state::tag_text_is_allowed(text)
}

/// `Ok(())` when every tag of `tags` carries text this surface stores, and the
/// [`invalid_tag`] refusal when one does not.
///
/// Read before anything is resolved, read or written, so a request carrying one
/// tag it will not take changes nothing at all — not the tags beside it in the
/// same request, and not the tag set the resource already carries.
pub fn check<E>(tags: &[Tag]) -> Result<(), crate::scaffolded::Scaffolded<E>> {
    let valid = tags
        .iter()
        .all(|tag| tag_key_is_valid(&tag.key) && tag_value_is_valid(&tag.value));
    match valid {
        true => Ok(()),
        false => Err(invalid_tag()),
    }
}

#[cfg(test)]
mod tests {
    //! The text rule itself. The crate's integration suite drives the refusal
    //! end to end over HTTP.

    use super::*;

    /// A tag with that key and value.
    fn tag(key: &str, value: &str) -> Tag {
        Tag {
            key: key.to_string(),
            value: value.to_string(),
        }
    }

    #[test]
    fn the_message_states_both_published_limits() {
        for limit in [MAX_TAG_KEY_CHARS, MAX_TAG_VALUE_CHARS] {
            assert!(
                INVALID_TAG_MESSAGE.contains(&limit.to_string()),
                "case {limit}: the fixed sentence must state the limit, got \
                 {INVALID_TAG_MESSAGE:?}"
            );
        }
    }

    #[test]
    fn a_tag_is_taken_exactly_when_its_key_and_value_are_in_the_published_class() {
        // (case, key, value, taken)
        let cases: [(&str, String, String, bool); 14] = [
            ("letters alone", "Team".into(), "platform".into(), true),
            (
                "every punctuation mark the class lists",
                "good.key:1".into(),
                "a+b-c=d._e:/f@g".into(),
                true,
            ),
            ("a separator inside the text", "cost center".into(), "unit 7".into(), true),
            ("digits", "1".into(), "2".into(), true),
            (
                "another script's letters",
                "Ключ".into(),
                "значение".into(),
                true,
            ),
            ("an empty value", "Team".into(), String::new(), true),
            (
                "a key at the published limit",
                "k".repeat(MAX_TAG_KEY_CHARS),
                "v".into(),
                true,
            ),
            (
                "a value at the published limit",
                "Team".into(),
                "v".repeat(MAX_TAG_VALUE_CHARS),
                true,
            ),
            ("a key outside the class", "bad#key".into(), "x".into(), false),
            ("a value outside the class", "Team".into(), "bad#value".into(), false),
            ("a symbol in the key", "key🙂".into(), "x".into(), false),
            ("an empty key", String::new(), "x".into(), false),
            (
                "a key one past the published limit",
                "k".repeat(MAX_TAG_KEY_CHARS + 1),
                "v".into(),
                false,
            ),
            (
                "a value one past the published limit",
                "Team".into(),
                "v".repeat(MAX_TAG_VALUE_CHARS + 1),
                false,
            ),
        ];
        for (case, key, value, taken) in cases {
            let checked = check::<()>(&[tag(&key, &value)]);
            assert_eq!(
                checked.is_ok(),
                taken,
                "case {case:?}: expected taken={taken}, got {:?}",
                checked.err().map(|_| INVALID_TAG_CODE)
            );
        }
    }

    #[test]
    fn one_tag_outside_the_class_refuses_the_whole_set() {
        let set = [tag("Team", "platform"), tag("bad#key", "x")];
        assert!(
            check::<()>(&set).is_err(),
            "a set carrying one tag outside the class must be refused whole"
        );
        assert!(
            check::<()>(&set[..1]).is_ok(),
            "the tag beside it is one this surface takes"
        );
    }
}
