// SPDX-License-Identifier: CC0-1.0

//! The pagination tokens this service's paged reads hand out, and the ONE decision a
//! submitted token is judged by.
//!
//! A `nextToken` is this service's own handle on a position in ONE walk: the operation
//! that minted it over the collection it was walking. It is not a position a caller can
//! name, so a token is accepted only when this service minted it for the very walk it
//! is submitted to — the same operation over the same collection, narrowed and
//! partitioned the same way — and anything else (a token another listing of this
//! service minted, one minted for another index or another bucket, a truncated or
//! corrupted token, a value nothing ever minted) names no position and is refused with
//! the modelled `ValidationException` and this service's sentence for that error class
//! ([`INVALID_PAGE_TOKEN`]).
//!
//! The alternative — reading the token as the cursor value itself — makes every string
//! a position: a token that names nothing in the walk being paged silently restarts it
//! at the first record, so a client that crossed two listings' tokens, or retried with
//! the wrong one, re-enumerates or skips records while every response still looks
//! healthy. Decode-or-refuse is what makes that a 400 instead.
//!
//! A token therefore carries BOTH halves of a position: the walk's own cursor value (the
//! last record the page that minted it reported) and a fingerprint over that value AND
//! the walk it was minted for, so a token whose cursor was edited names no position
//! either. Both are wrapped in one opaque base64 value, because a pagination token is a
//! handle and not a record identifier the caller may read, build or edit.

use ::base64::Engine as _;
use ::sha2::{Digest as _, Sha256};

/// The sentence this service answers for a `nextToken` it did not mint for the walk the
/// token was submitted to, whatever is wrong with the token. ONE fixed sentence: it
/// states that the token names no page and carries nothing from the request, so the
/// rejected value is not echoed back and no cursor form is disclosed.
pub const INVALID_PAGE_TOKEN: &str = "Invalid page token";

/// The refusal for such a token: the modelled 400 for this error class, with
/// [`INVALID_PAGE_TOKEN`] as its whole body. The sentence is about the request's
/// pagination rather than about a member's own form, so it names no `fieldList` entry.
pub fn invalid_page_token() -> super::LookupError {
    super::LookupError::invalid_request(INVALID_PAGE_TOKEN)
}

/// How a token this module mints is laid out, so a later layout can be told from this
/// one instead of being read as a position in it.
const TOKEN_FORMAT: u8 = 1;

/// How many bytes of the fingerprint a token carries. Eight bytes is far more than two
/// positions of one emulator ever need to be told apart, and keeps the token short
/// enough for the shortest `nextToken` this service models (512 characters).
const FINGERPRINT_BYTES: usize = 8;

/// Separates the parts of a walk's description, so two different walks cannot describe
/// themselves with the same string. It is a character no bucket name, index name,
/// prefix or operation name holds.
const SCOPE_SEPARATOR: char = '\u{1f}';

/// The base64 alphabet a token is written in: URL-safe and unpadded, so a token is one
/// word a client can carry anywhere it carries the rest of the request.
const TOKEN_ALPHABET: ::base64::engine::GeneralPurpose =
    ::base64::engine::general_purpose::URL_SAFE_NO_PAD;

/// ONE paged walk of this service: what a token minted by it is bound to.
///
/// A handler builds the cursor for the walk it is about to report — the operation, and
/// the members that decide WHICH records that walk visits and in what partition — then
/// asks it for the position a submitted token resumes at and for the token the page it
/// reported hands back. Members that decide only HOW MUCH of the walk one response
/// carries (a page size) are deliberately not part of it: a client may ask for a
/// different page size on the next page and still be resuming the same walk.
#[derive(Debug, Clone)]
pub struct Cursor {
    /// The walk's description, as [`Cursor::new`] builds it.
    scope: String,
}

impl Cursor {
    /// The cursor for the walk `operation` performs over the collection `walk`
    /// describes: the collection's own identity (the bucket, the index) followed by
    /// whatever narrows or partitions it (a prefix, a segment).
    pub fn new(operation: &str, walk: &[&str]) -> Self {
        let mut scope = String::from(operation);
        for part in walk {
            scope.push(SCOPE_SEPARATOR);
            scope.push_str(part);
        }
        Self { scope }
    }

    /// The record the page being reported resumes AFTER, or `None` for a request that
    /// carries no token and so asks for the walk's first page.
    ///
    /// The one error is a token this walk did not mint ([`invalid_page_token`]).
    pub fn resume_after(&self, token: Option<&str>) -> Result<Option<String>, super::LookupError> {
        match token {
            None => Ok(None),
            Some(token) => match self.position(token) {
                Some(position) => Ok(Some(position)),
                None => Err(invalid_page_token()),
            },
        }
    }

    /// The `nextToken` a page reports: `position` is the last record that page carried
    /// while records are left, and `None` once the walk is drained — a last page carries
    /// no token.
    pub fn mint(&self, position: Option<&str>) -> Option<String> {
        let position = position?;
        let mut payload = Vec::with_capacity(1 + FINGERPRINT_BYTES + position.len());
        payload.push(TOKEN_FORMAT);
        payload.extend_from_slice(&fingerprint(&self.scope, position));
        payload.extend_from_slice(position.as_bytes());
        Some(TOKEN_ALPHABET.encode(payload))
    }

    /// The position `token` names in THIS walk, or `None` when this walk did not mint
    /// it: a value outside the alphabet, a payload too short to hold a position, a
    /// layout this module does not write, a position another walk was minted for, a
    /// position edited since it was minted, or one that is not the text a cursor value
    /// is.
    fn position(&self, token: &str) -> Option<String> {
        let payload = TOKEN_ALPHABET.decode(token).ok()?;
        let (format, rest) = payload.split_first()?;
        if *format != TOKEN_FORMAT || rest.len() <= FINGERPRINT_BYTES {
            return None;
        }
        let (minted, position) = rest.split_at(FINGERPRINT_BYTES);
        let position = String::from_utf8(position.to_vec()).ok()?;
        (minted == fingerprint(&self.scope, &position)).then_some(position)
    }
}

/// The fingerprint a token carries: the leading [`FINGERPRINT_BYTES`] of a digest over
/// the walk's description AND the position, which is what makes a token minted for one
/// walk unreadable by another without the token having to spell the walk out, and an
/// edited token unreadable by the walk that minted it.
///
/// An integrity check rather than a secret: a position is only ever a place in a walk
/// the caller is already being served, so nothing is withheld by it.
fn fingerprint(scope: &str, position: &str) -> [u8; FINGERPRINT_BYTES] {
    let mut digest = Sha256::new();
    digest.update(scope.as_bytes());
    digest.update([0_u8]);
    digest.update(position.as_bytes());
    let digest = digest.finalize();
    let mut fingerprint = [0_u8; FINGERPRINT_BYTES];
    fingerprint.copy_from_slice(&digest[..FINGERPRINT_BYTES]);
    fingerprint
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every row is a walk, described the way a handler describes its own: the rows
    /// differ along the operation, the collection, what narrows it and how it is
    /// partitioned.
    fn walks() -> Vec<(&'static str, Cursor)> {
        vec![
            (
                "a list of one index's vectors, unsegmented",
                Cursor::new("ListVectors", &["bucket", "index", "1", "0"]),
            ),
            (
                "the same index, the first of four segments",
                Cursor::new("ListVectors", &["bucket", "index", "4", "0"]),
            ),
            (
                "the same index, the second of four segments",
                Cursor::new("ListVectors", &["bucket", "index", "4", "1"]),
            ),
            (
                "a sibling index of the same bucket",
                Cursor::new("ListVectors", &["bucket", "sibling", "1", "0"]),
            ),
            (
                "the same index name in another bucket",
                Cursor::new("ListVectors", &["other-bucket", "index", "1", "0"]),
            ),
            (
                "a query over the same index",
                Cursor::new("QueryVectors", &["bucket", "index"]),
            ),
            (
                "a list of the bucket's indexes, unnarrowed",
                Cursor::new("ListIndexes", &["bucket", ""]),
            ),
            (
                "the same list narrowed by a prefix",
                Cursor::new("ListIndexes", &["bucket", "idx"]),
            ),
            (
                "a list of the account's vector buckets",
                Cursor::new("ListVectorBuckets", &[""]),
            ),
        ]
    }

    /// A token resumes the walk that minted it, at the position it was minted for,
    /// whatever that position's text is.
    #[test]
    fn a_token_resumes_the_walk_that_minted_it() {
        let positions = [
            "v0001",
            "a",
            "a key with spaces and / slashes",
            "ключ",
            &"k".repeat(1024),
        ];
        for (case, cursor) in walks() {
            for position in positions {
                let token = cursor
                    .mint(Some(position))
                    .expect("a position mints a token");
                let resumed = cursor.resume_after(Some(&token));
                assert!(
                    matches!(&resumed, Ok(Some(resumed)) if resumed == position),
                    "case {case:?}: position {position:?} must resume at itself, \
                     got {resumed:?}"
                );
            }
        }
    }

    /// A token minted by one walk names no position in any OTHER walk, so every pair of
    /// the rows above refuses the other's token.
    #[test]
    fn a_token_another_walk_minted_is_refused() {
        let walks = walks();
        for (minting_case, minting) in &walks {
            let token = minting.mint(Some("v0001")).expect("a token");
            for (reading_case, reading) in &walks {
                if reading_case == minting_case {
                    continue;
                }
                let read = reading.resume_after(Some(&token));
                assert!(
                    read.is_err(),
                    "case {reading_case:?}: a token minted by {minting_case:?} names no \
                     position here, got {read:?}"
                );
            }
        }
    }

    /// A value no walk minted is refused, whatever shape it has: the rows differ along
    /// how a token can fail to be one — alphabet, length, layout, and a payload whose
    /// fingerprint is right but whose position is missing.
    #[test]
    fn a_value_nothing_minted_is_refused() {
        let cursor = Cursor::new("ListVectors", &["bucket", "index", "1", "0"]);
        let bare_fingerprint = {
            let mut payload = vec![TOKEN_FORMAT];
            payload.extend_from_slice(&fingerprint(&cursor.scope, ""));
            TOKEN_ALPHABET.encode(payload)
        };
        let other_format = {
            let mut payload = vec![TOKEN_FORMAT + 1];
            payload.extend_from_slice(&fingerprint(&cursor.scope, "v0001"));
            payload.extend_from_slice(b"v0001");
            TOKEN_ALPHABET.encode(payload)
        };
        // The token of a real position, with its position edited by one byte: the walk
        // minted a token for `v0001`, not for this.
        let edited = {
            let mut payload = vec![TOKEN_FORMAT];
            payload.extend_from_slice(&fingerprint(&cursor.scope, "v0001"));
            payload.extend_from_slice(b"v0002");
            TOKEN_ALPHABET.encode(payload)
        };
        let rows: Vec<(&str, String)> = vec![
            ("a bare record key", "v0001".to_string()),
            ("a bare number", "17".to_string()),
            ("a hand-written base64 word", "cGFnZS10d28=".to_string()),
            ("a value outside the alphabet", "*not base64*".to_string()),
            ("the empty value", String::new()),
            ("a one-character value", "-".to_string()),
            ("a payload carrying no position", bare_fingerprint),
            ("a layout this service does not write", other_format),
            ("a token whose position was edited", edited),
        ];
        for (case, token) in rows {
            let read = cursor.resume_after(Some(&token));
            assert!(
                read.is_err(),
                "case {case:?}: must be refused, got {read:?}"
            );
        }
    }

    /// The token is a handle, not the record it points at: it carries neither the
    /// position's own text nor the walk's description.
    #[test]
    fn a_token_discloses_neither_the_position_nor_the_walk() {
        let cursor = Cursor::new("ListVectors", &["issuer-bucket", "issuer-index", "1", "0"]);
        let token = cursor.mint(Some("issuer-key")).expect("a token");
        for (case, internal) in [
            ("the position", "issuer-key"),
            ("the bucket", "issuer-bucket"),
            ("the index", "issuer-index"),
            ("the operation", "ListVectors"),
        ] {
            assert!(
                !token.contains(internal),
                "case {case:?}: {internal:?} must not be readable in {token:?}"
            );
        }
    }

    /// A drained walk hands back no token.
    #[test]
    fn a_drained_walk_mints_no_token() {
        let cursor = Cursor::new("ListVectors", &["bucket", "index", "1", "0"]);
        let minted = cursor.mint(None);
        assert!(
            minted.is_none(),
            "case the last page: no token must be minted, got {minted:?}"
        );
    }
}
