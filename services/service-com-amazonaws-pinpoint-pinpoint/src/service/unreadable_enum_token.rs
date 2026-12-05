// SPDX-License-Identifier: CC0-1.0

//! How this service refuses a request body carrying a token that no enumerated type of
//! its model accepts.
//!
//! Such a token is not a value that broke a constraint: the layer that READS the body
//! cannot bind it to the enumerated type at all, so it never builds an input for the
//! constraint walk to inspect, and what it reports is its own reading failure — the type
//! it was binding, the string it was handed, the members that type accepts, and WHERE in
//! the submitted text it stopped. That is a different report from the member-by-member
//! clause a broken constraint carries, and this module is the one place it is stated.
//!
//! # Why it takes two steps
//!
//! The framework asks a service for the words of a refusal
//! (`smithy_server_runtime::Service::override_refusal`) with the violations ALONE — no
//! request — while the position is a fact about the submitted BYTES. So the sentence is
//! stated where the violation is known ([`unreadable_token_message`], with [`note`]
//! recording what the position has to be read for), and the position is added where the
//! request is in hand ([`with_token_position`], from the wrapper the service serves its
//! operations through). The shared plumbing that carries a note from the one to the other
//! is `service_common::restated_refusal`.
//!
//! # The order the accepted members are listed in
//!
//! The reading layer lists the members of the type it could not bind in neither the
//! model's order nor any sorted order: it lists them as they come out of the LOOKUP it
//! binds a token through, which is a hash-table walk — so the order is a function of the
//! member NAMES and of how many there are, deterministic for one type and the same on
//! every call ([`listed_in_lookup_order`]). Two tables decide it: the map the lookup is
//! built from, walked bucket by bucket ([`in_map_order`]), and the lookup's own table,
//! walked slot by slot with the members that collided after it ([`listed_in_lookup_order`]).
//! Both are keyed on the 32-bit, 31-based string hash of a member's name
//! ([`name_hash`]), which is the hash the tree already states for this layer.
//!
//! That is a DIFFERENT table from the one the constraint validator of such a front door
//! lists an enumerated type's values from (`service_common::validation_message`'s own
//! reading of that listing): this one is the reader's lookup, reached while the body is
//! still being read, and the two are not the same walk.

use aws_smithy_runtime_api::http::{Request as RtRequest, Response as RtResponse};
use serde_json::Value;

/// The segment a dotted member path takes from a collection into its element, as the
/// constraint walk spells it (`aws_smithy_schema_server::constraints::path`): it names no
/// member, so it is stepped over when reading which member a path is about.
const COLLECTION_STEP: &str = "member";

/// The members of the note this refusal leaves for the position to be added to it: the
/// token whose position is wanted, and the sentence it is added to. Private to this
/// module — the note is opaque to the plumbing that carries it.
const NOTED_TOKEN: &str = "token";
/// See [`NOTED_TOKEN`].
const NOTED_MESSAGE: &str = "message";

/// The number of buckets the map the lookup is built from starts with.
const MAP_INITIAL_BUCKETS: usize = 16;

/// The load that map is kept under, as a fraction: it doubles as soon as its entries
/// would pass `MAP_LOAD_NUMERATOR / MAP_LOAD_DENOMINATOR` of its buckets.
const MAP_LOAD_NUMERATOR: usize = 3;
/// The denominator of that fraction — see [`MAP_LOAD_NUMERATOR`].
const MAP_LOAD_DENOMINATOR: usize = 4;

/// The slot counts the lookup's own table is sized at, by how many members it holds: the
/// smallest table for a handful of members, the next one up to a dozen, and from there
/// the smallest power of two that keeps the members under four fifths of the slots
/// ([`lookup_slots`]).
const SMALLEST_LOOKUP_SLOTS: usize = 8;
/// See [`SMALLEST_LOOKUP_SLOTS`].
const SMALL_LOOKUP_ENTRIES: usize = 5;
/// See [`SMALLEST_LOOKUP_SLOTS`].
const SECOND_LOOKUP_SLOTS: usize = 16;
/// See [`SMALLEST_LOOKUP_SLOTS`].
const SECOND_LOOKUP_ENTRIES: usize = 12;
/// See [`SMALLEST_LOOKUP_SLOTS`].
const THIRD_LOOKUP_SLOTS: usize = 32;

/// The sentence this service refuses a token it could not bind to an enumerated type
/// with: the type it was binding, the string the request supplied, and the members that
/// type accepts in the order the lookup lists them.
///
/// Everything but those three is fixed text. The position the reading stopped at is added
/// by [`with_token_position`], which is where the submitted bytes are in hand.
#[must_use]
pub fn unreadable_token_message(type_name: &str, token: &str, accepted: &[String]) -> String {
    format!(
        "Cannot deserialize value of type `{type_name}` from String \"{token}\": not one of \
         the values accepted for Enum class: [{}]",
        listed_in_lookup_order(accepted).join(", ")
    )
}

/// The enumerated type a dotted member path is about, as this model names it.
///
/// The reading layer reports the TYPE it was binding, and this model names every member
/// that carries an enumerated type after that type (`AddressConfiguration$ChannelType`
/// carries `ChannelType`), so the member the path ends at names it. The path is spelled in
/// the lowerCamel form the wire uses, which is restored to the model's spelling, and the
/// steps a path takes through a collection — the collection step and a list element's
/// position — name no member and are stepped over.
#[must_use]
pub fn enum_type_named_by(path: &str) -> String {
    let member = path
        .rsplit('.')
        .find(|segment| {
            !segment.is_empty()
                && *segment != COLLECTION_STEP
                && !segment.chars().all(|character| character.is_ascii_digit())
        })
        .unwrap_or(path);
    let mut characters = member.chars();
    match characters.next() {
        Some(first) => first.to_uppercase().chain(characters).collect(),
        None => String::new(),
    }
}

/// Record that the request being served was refused for a token at an enumerated type, so
/// the position the reading stopped at can be added to `message` once the request is in
/// hand ([`with_token_position`]).
pub fn note(token: &str, message: &str) {
    ::service_common::restated_refusal::note_refusal(
        &::serde_json::json!({ NOTED_TOKEN: token, NOTED_MESSAGE: message }).to_string(),
    );
}

/// `resp` with the position the reading stopped at added to the sentence it carries, for
/// the request `noted` was recorded for.
///
/// Returned untouched when there is nothing to add: no token was noted (the response is
/// not this refusal at all), the request's body is not in hand, or the noted token is not
/// in the submitted text — which is the case for a token this service elided before it
/// reached the refusal, and for one the request carried outside its body.
#[must_use]
pub fn with_token_position(req: &RtRequest, resp: RtResponse, noted: Option<&str>) -> RtResponse {
    let Some(noted) = noted else {
        return resp;
    };
    let Ok(note) = ::serde_json::from_str::<Value>(noted) else {
        return resp;
    };
    let (Some(token), Some(message)) = (
        note.get(NOTED_TOKEN).and_then(Value::as_str),
        note.get(NOTED_MESSAGE).and_then(Value::as_str),
    ) else {
        return resp;
    };
    let Some(submitted) = req.body().bytes() else {
        return resp;
    };
    let Some((line, column)) = token_position(submitted, token) else {
        return resp;
    };
    let stated = format!("{message}\n{}", position_stated(line, column));
    ::service_common::error_detail_member::with_restated_detail_member(
        resp,
        &super::MODELLED_ERROR_SHAPES,
        super::RENDERED_MESSAGE_MEMBER,
        super::RENDERED_MESSAGE_MEMBER,
        &stated,
    )
}

/// How the reading layer states the position it stopped at: the line and the column of
/// the submitted text, both counted from one.
#[must_use]
pub fn position_stated(line: usize, column: usize) -> String {
    format!("Line {line}, column {column}")
}

/// The position the reading of `submitted` stopped at for `token`: the line and column
/// the token BEGINS at in the document as the reader read it — the submitted text with the
/// whitespace BETWEEN its tokens not counted, since that whitespace is no part of any token
/// and a caller may write as much or as little of it as it likes.
///
/// Both are counted from one and a column counts bytes from the start of its line, which is
/// the convention the reader reports in. `None` when the submitted text carries no such
/// token, or is not text at all.
#[must_use]
pub fn token_position(submitted: &[u8], token: &str) -> Option<(usize, usize)> {
    let document = ::std::str::from_utf8(submitted).ok()?;
    let read = as_read(document);
    let quoted = format!("\"{token}\"");
    let at = read.find(&quoted)?;
    let line = 1 + read[..at].matches('\n').count();
    let line_start = read[..at].rfind('\n').map_or(0, |newline| newline + 1);
    Some((line, at - line_start + 1))
}

/// `document` as the reader reads it: every token as submitted, and the whitespace between
/// them dropped.
///
/// Whitespace INSIDE a string is part of that string's token and is kept, escapes and all,
/// so a value carrying blanks keeps its own length.
fn as_read(document: &str) -> String {
    let mut read = String::with_capacity(document.len());
    let mut inside_string = false;
    let mut escaped = false;
    for character in document.chars() {
        if inside_string {
            read.push(character);
            if escaped {
                escaped = false;
            } else if character == '\\' {
                escaped = true;
            } else if character == '"' {
                inside_string = false;
            }
            continue;
        }
        if character == '"' {
            inside_string = true;
            read.push(character);
            continue;
        }
        if !character.is_whitespace() {
            read.push(character);
        }
    }
    read
}

/// The members of an enumerated type in the order the lookup that binds a token lists
/// them (see the module docs).
///
/// The lookup holds each member at the slot its name's hash masks to; a member whose slot
/// is taken goes to the second area, at half that slot, and one whose place there is taken
/// as well goes after both, in the order the members were put in. The walk that lists them
/// reads the whole table in that order: the slots, then the second area, then the rest.
#[must_use]
pub fn listed_in_lookup_order(accepted: &[String]) -> Vec<&str> {
    let slots = lookup_slots(accepted.len());
    let mut held: Vec<Option<&str>> = vec![None; slots];
    let mut collided: Vec<Option<&str>> = vec![None; slots / 2];
    let mut rest: Vec<&str> = Vec::new();
    for name in in_map_order(accepted) {
        let slot = (name_hash(name) as usize) & (slots - 1);
        if held[slot].is_none() {
            held[slot] = Some(name);
        } else if collided[slot >> 1].is_none() {
            collided[slot >> 1] = Some(name);
        } else {
            rest.push(name);
        }
    }
    held.into_iter()
        .chain(collided)
        .flatten()
        .chain(rest)
        .collect()
}

/// How many slots the lookup's table holds for `entries` members (see
/// [`SMALLEST_LOOKUP_SLOTS`]).
fn lookup_slots(entries: usize) -> usize {
    if entries <= SMALL_LOOKUP_ENTRIES {
        return SMALLEST_LOOKUP_SLOTS;
    }
    if entries <= SECOND_LOOKUP_ENTRIES {
        return SECOND_LOOKUP_SLOTS;
    }
    // From here the table is the smallest power of two leaving a quarter of the members
    // again as free slots.
    let needed = entries + (entries >> 2);
    let mut slots = THIRD_LOOKUP_SLOTS;
    while slots < needed {
        slots += slots;
    }
    slots
}

/// `accepted` in the order the map the lookup is built from is walked: bucket by bucket,
/// and inside one bucket in the order the members were put in — which is the order the
/// type declares them, so the order they arrive here.
fn in_map_order(accepted: &[String]) -> Vec<&str> {
    let buckets = map_buckets(accepted.len());
    let mut ordered: Vec<(usize, usize, &str)> = accepted
        .iter()
        .enumerate()
        .map(|(at, name)| (map_bucket_of(name, buckets), at, name.as_str()))
        .collect();
    ordered.sort_by_key(|(bucket, at, _)| (*bucket, *at));
    ordered.into_iter().map(|(_, _, name)| name).collect()
}

/// How many buckets that map holds once `entries` entries have been put into it:
/// [`MAP_INITIAL_BUCKETS`], doubled for as long as the entries would pass the load it is
/// kept under.
fn map_buckets(entries: usize) -> usize {
    let mut buckets = MAP_INITIAL_BUCKETS;
    while entries * MAP_LOAD_DENOMINATOR > buckets * MAP_LOAD_NUMERATOR {
        buckets += buckets;
    }
    buckets
}

/// The bucket `name` lands in, in a map of `buckets` buckets: the hash mixed with its own
/// high half — so names differing only above the mask still spread — and then masked,
/// which is the whole index because the count is a power of two.
fn map_bucket_of(name: &str, buckets: usize) -> usize {
    let hash = name_hash(name);
    ((hash ^ (hash >> 16)) as usize) & (buckets - 1)
}

/// The 32-bit string hash both tables are keyed on, which is the one the tree already
/// states for the layer in front of these services
/// ([`::service_common::validation_message::string_hash`]): `hash = 31 * hash + unit` over
/// the name's UTF-16 code units, in wrapping arithmetic. It decides a listing order and
/// nothing else.
fn name_hash(name: &str) -> u32 {
    ::service_common::validation_message::string_hash(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Both tables grow as the members they hold pass the load they are kept under: the
    /// rows are the counts either side of each step.
    #[test]
    fn the_tables_grow_as_the_members_pass_the_load_they_are_kept_under() {
        for (entries, buckets) in [(0, 16), (12, 16), (13, 32), (24, 32), (25, 64)] {
            assert_eq!(
                map_buckets(entries),
                buckets,
                "case {entries} entries: expected {buckets} buckets, got {}",
                map_buckets(entries)
            );
        }
        for (entries, slots) in [
            (0, 8),
            (5, 8),
            (6, 16),
            (12, 16),
            (13, 32),
            (26, 32),
            (27, 64),
        ] {
            assert_eq!(
                lookup_slots(entries),
                slots,
                "case {entries} entries: expected {slots} slots, got {}",
                lookup_slots(entries)
            );
        }
    }

    /// RULE: the listing is the lookup's own hash-table walk, which is neither the order
    /// the members are declared in nor any sorted order — and it holds every member
    /// exactly once. The sequence pinned here is the walk's output for the thirteen
    /// members of the channel type, which is the one this service's sends carry; the rows
    /// below check the same two properties for the other enumerated types of this model,
    /// whose member counts span the table sizes the walk sizes itself at.
    #[test]
    fn the_listing_is_the_lookup_walk_over_the_accepted_members() {
        let channels = accepted(crate::ops::types::CHANNEL_TYPE_VALUES);
        assert_eq!(
            listed_in_lookup_order(&channels),
            vec![
                "IN_APP",
                "ADM",
                "APNS_VOIP",
                "GCM",
                "VOICE",
                "APNS_VOIP_SANDBOX",
                "APNS",
                "SMS",
                "PUSH",
                "BAIDU",
                "EMAIL",
                "CUSTOM",
                "APNS_SANDBOX",
            ],
            "expected the lookup's walk over the channel type's members"
        );
        for values in [
            crate::ops::types::ALIGNMENT_VALUES,
            crate::ops::types::ATTRIBUTE_TYPE_VALUES,
            crate::ops::types::CHANNEL_TYPE_VALUES,
            crate::ops::types::DAY_OF_WEEK_VALUES,
            crate::ops::types::FREQUENCY_VALUES,
            crate::ops::types::JOB_STATUS_VALUES,
        ] {
            let members = accepted(values);
            let listed = listed_in_lookup_order(&members);
            assert_eq!(
                listed.len(),
                members.len(),
                "case {values:?}: expected every member listed once, got {listed:?}"
            );
            for member in &members {
                assert!(
                    listed.contains(&member.as_str()),
                    "case {member:?}: expected it in the listing, got {listed:?}"
                );
            }
        }
        // The walk is a hash-table walk: for a type with more than a couple of members it
        // states them in neither of the two orders a caller might expect.
        let sorted: Vec<&str> = crate::ops::types::CHANNEL_TYPE_VALUES.to_vec();
        assert_ne!(
            listed_in_lookup_order(&channels),
            sorted,
            "expected the lookup's walk rather than the sorted member set"
        );
    }

    /// The accepted member set of one enumerated type, as a violation carries it.
    fn accepted(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_string()).collect()
    }

    /// One row of the position table: the document as submitted, the token read in it,
    /// and the position the reader reports for that token.
    type PositionCase = (&'static str, &'static str, Option<(usize, usize)>);

    /// The position is where the token BEGINS in the document as the reader read it, so
    /// the whitespace a caller wrote between the tokens moves nothing. The rows are one
    /// document written three ways — compact, with blanks after the punctuation, and over
    /// several lines — one with a value carrying blanks of its own, and a token the
    /// document does not carry at all.
    #[test]
    fn the_position_is_where_the_token_begins_in_the_document_as_read() {
        let cases: &[PositionCase] = &[
            (r#"{"a":"X"}"#, "X", Some((1, 6))),
            (r#"{"a": "X"}"#, "X", Some((1, 6))),
            ("{\n  \"a\" : \"X\"\n}", "X", Some((1, 6))),
            (r#"{"a": ["W W", "X"]}"#, "X", Some((1, 13))),
            (r#"{"a": "X"}"#, "Y", None),
        ];
        for (submitted, token, expected) in cases {
            let at = token_position(submitted.as_bytes(), token);
            assert_eq!(
                at, *expected,
                "case {submitted:?}/{token:?}: expected {expected:?}, got {at:?}"
            );
        }
    }

    /// The type a path is about is the member it ends at, in the model's spelling: the
    /// rows are a member of a structure inside a map entry, a list element, and a
    /// top-level member.
    #[test]
    fn the_type_is_named_by_the_member_the_path_ends_at() {
        for (path, expected) in [
            ("messageRequest.addresses.+15555550100.member.channelType", "ChannelType"),
            ("endpointBatchRequest.item.1.member.channelType", "ChannelType"),
            ("writeJourneyRequest.state", "State"),
        ] {
            assert_eq!(
                enum_type_named_by(path),
                expected,
                "case {path:?}: expected {expected}, got {}",
                enum_type_named_by(path)
            );
        }
    }
}
