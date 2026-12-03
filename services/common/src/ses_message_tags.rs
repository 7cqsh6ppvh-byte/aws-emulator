// SPDX-License-Identifier: CC0-1.0

//! The form a MESSAGE TAG a send carries has to meet, shared by the two SES surfaces.
//!
//! Both email APIs let a send stamp the message with name/value pairs — "a list of tags, in
//! the form of name/value pairs, to apply to an email that you send" — and both document ONE
//! form for them: "It can only contain ASCII letters (a–z, A–Z), numbers (0–9), underscores
//! (_), or dashes (-)" and "It can contain no more than 256 characters"
//! (`MessageTag$Name`, `MessageTag$Value` of either model). The reading and the sentences SES
//! refuses a tag outside that form with therefore live here once, so the classic surface and
//! the v2 surface cannot disagree about which tag set a send may carry or about how its
//! defect reads.
//!
//! What stays with each service is the ERROR ENVELOPE a defect is reported in — the classic
//! query surface answers the sender fault its clients branch on, the v2 surface its own
//! modelled client error — not the form or the wording.

/// How many characters a message tag's name or value may carry: "It can contain no more than
/// 256 characters" (`MessageTag$Name`, `MessageTag$Value`).
pub const MAX_TAG_LENGTH: usize = 256;

/// Which member of a message tag a refusal is about: the two are refused by their own
/// sentences, since each states what IT may carry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TagMember {
    /// `MessageTag$Name`, which names the characteristic the tag reports.
    Name,
    /// `MessageTag$Value`, which is what that characteristic IS for this message.
    Value,
}

impl TagMember {
    /// The member as the refusal names it.
    fn written(self) -> &'static str {
        match self {
            Self::Name => "name",
            Self::Value => "value",
        }
    }
}

/// The defect in the tags one message carries, or `None` when SES would publish them all.
///
/// Each pair is read in the order the request lists them, and each tag's criteria in the
/// order its member states them: the character set first — the FORM of the text, so a defect
/// in it is reported as the value SES could not read ([`invalid_tag_name`],
/// [`invalid_tag_value`]) — and then the 256-character ceiling, which is a bound on text SES
/// can read, so breaking it is reported as the bound it is ([`tag_text_too_long`]) and the
/// text is not echoed.
///
/// The name is what names the tag, so it carries at least one character, and it names ONE tag
/// of the message: a second tag of the same name states a second value for the same
/// characteristic, which is no tag set ([`duplicate_tag`]). A value may be empty, and it
/// admits two marks a name does not ([`is_tag_value`]). The first tag with a defect is the
/// one reported.
#[must_use]
pub fn tags_defect<'tags>(
    tags: impl IntoIterator<Item = (&'tags str, &'tags str)>,
) -> Option<String> {
    let mut seen: ::std::collections::BTreeSet<&str> = ::std::collections::BTreeSet::new();
    for (name, value) in tags {
        if name.is_empty() || !is_tag_name(name) {
            return Some(invalid_tag_name(name));
        }
        if !is_tag_value(value) {
            return Some(invalid_tag_value(value));
        }
        if is_too_long(name) {
            return Some(tag_text_too_long(TagMember::Name));
        }
        if is_too_long(value) {
            return Some(tag_text_too_long(TagMember::Value));
        }
        if !seen.insert(name) {
            return Some(duplicate_tag(name));
        }
    }
    None
}

/// How SES refuses a message tag whose name or value is longer than one may be: the fixed
/// text naming the member and the ceiling it exceeded, with nothing of the request echoed —
/// the text the caller sent is not what the rule is about, the count of its characters is.
#[must_use]
pub fn tag_text_too_long(member: TagMember) -> String {
    format!(
        "Tag {} cannot exceed {MAX_TAG_LENGTH} characters.",
        member.written()
    )
}

/// Whether `text` is longer than a message tag's name or value may be: "It can contain no
/// more than 256 characters", counted in characters rather than bytes.
fn is_too_long(text: &str) -> bool {
    text.chars().count() > MAX_TAG_LENGTH
}

/// How SES refuses a message that carries two tags of ONE name: the fixed text
/// `Duplicate tag <` and `>`, with the name the request repeated as its one variable part.
#[must_use]
pub fn duplicate_tag(name: &str) -> String {
    format!("Duplicate tag <{name}>")
}

/// Whether a message tag's NAME is written in the characters the refusal for a name
/// enumerates ([`TAG_NAME_FORM`]). How LONG it may be is the member's other criterion, read
/// on its own ([`is_too_long`]).
#[must_use]
pub fn is_tag_name(name: &str) -> bool {
    name.chars()
        .all(|character| character.is_ascii_alphanumeric() || character == '_' || character == '-')
}

/// Whether a message tag's VALUE is written in the characters a value may be.
///
/// A wider set than a name's: a value also carries the two marks an address is written with,
/// `.` and `@`, which is what SES's own refusal for a value enumerates beside the letters,
/// digits, underscore and dash a name admits ([`TAG_VALUE_FORM`]). A value is what a
/// characteristic of the message IS — a campaign stamped with its version, a sender's
/// address — so the two members state different sets and each refusal states its own.
#[must_use]
pub fn is_tag_value(value: &str) -> bool {
    value.chars().all(|character| {
        character.is_ascii_alphanumeric()
            || character == '_'
            || character == '-'
            || character == '.'
            || character == '@'
    })
}

/// How SES refuses a message tag whose NAME is outside the form its member states: the
/// fixed text around the name the request spelled, stating the characters the form admits.
#[must_use]
pub fn invalid_tag_name(name: &str) -> String {
    format!("Invalid tag name <{name}>: {TAG_NAME_FORM}")
}

/// How SES refuses a message tag whose VALUE is outside the form a value has to meet: the
/// same sentence about the value the request spelled, stating the wider set a value admits.
#[must_use]
pub fn invalid_tag_value(value: &str) -> String {
    format!("Invalid tag value <{value}>: {TAG_VALUE_FORM}")
}

/// The form a message tag's NAME has to meet, as SES states it in the refusal: the
/// characters `MessageTag$Name` admits.
const TAG_NAME_FORM: &str = "only alphanumeric ASCII characters, '_',  '-' are allowed.";

/// The form a message tag's VALUE has to meet, as SES states it in the refusal for a value:
/// the name's characters and the two marks of an address besides.
const TAG_VALUE_FORM: &str =
    "only alphanumeric ASCII characters, '_',  '-' , '.', '@' are allowed.";
