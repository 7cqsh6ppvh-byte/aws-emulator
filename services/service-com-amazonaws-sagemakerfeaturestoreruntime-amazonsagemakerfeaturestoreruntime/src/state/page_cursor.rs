// SPDX-License-Identifier: CC0-1.0

//! The page cursor `ListRecords` resumes a listing at, and the token it travels as.
//!
//! A token this service hands back comes STRAIGHT BACK as the next request's `NextToken`,
//! so it has to be inside the maximum the model declares for the member it is serialized
//! into: `ListRecordsNextToken` is `@length 1..8192` on the response member and on the
//! request member alike (`smithy_query(query="shape", shape="ListRecordsNextToken")`),
//! while the identifier a page resumes at is a `ValueAsString`, bounded only at
//! `@length 0..358400`. A token that carried the resume identifier whole would therefore
//! grow with it and cross its own maximum, and the boundary validator would refuse the
//! very token this service minted — dead-ending a listing whose caller did nothing wrong.
//!
//! So a cursor is encoded in a form whose length is bounded no matter how long the
//! identifier it resumes at. An identifier short enough to fit travels WHOLE, which is
//! what makes a cursor name an identifier and not a position. A longer one travels as its
//! leading characters plus two digests, each of which names one whole identifier: the
//! record the page resumes AT — the first record it did not return — and the last record
//! it DID return. No field of either form is a count of records, so nothing in a cursor
//! moves with the records a caller adds or removes between two pages: the resumed walk
//! starts at the record the first digest names wherever it now sits among the records
//! sharing the prefix, continues just past the record the second digest names when the
//! first record is gone, and starts at the first record carrying the prefix when the group
//! holds neither any more. That last fallback can only repeat identifiers the listing has
//! already served — never step over one it has not — which is the guarantee the whole form
//! gives as well: a cursor naming a record the group no longer holds resumes at the
//! records above it.
//!
//! A cursor is also SCOPED to the listing that issued it. A page token names a position in
//! ONE feature group's ordered store, so the group the page was listed from is bound into
//! the token and checked when it comes back: a token replayed against another feature
//! group names nothing in that group's listing and does not decode, exactly as a token
//! this service never issued does not. Both are refused the one way a cursor can be
//! refused ([`INVALID_TOKEN_MESSAGE`]), so a token is never a cross-group read primitive.

use ::sha2::{Digest, Sha256};

use super::{FeatureGroupStore, StoredRecord};

/// The modelled maximum length of a `ListRecords` page token.
///
/// `ListRecordsRequest$NextToken` and `ListRecordsResponse$NextToken` both target
/// `ListRecordsNextToken`, modelled `@length 1..8192`, so this one bound governs both the
/// token this service mints and the token a client resumes with.
pub const MAX_NEXT_TOKEN_LENGTH: usize = 8192;

/// What one token's payload may hold: a token is the hex of its payload, two characters
/// per byte.
const MAX_PAYLOAD_BYTES: usize = MAX_NEXT_TOKEN_LENGTH / 2;

/// The characters the per-process key takes in a payload (a `u64` as 16 hex digits).
const KEY_LENGTH: usize = 16;

/// The characters a digest takes in a payload (SHA-256 as hex).
const DIGEST_LENGTH: usize = 64;

/// How a page token this service did not issue for THIS listing is refused.
///
/// One text for every way a `NextToken` can fail to name a page of the listing it arrived
/// on — hex that is not a payload, a payload this process never minted, a cursor issued
/// for another feature group — because they are one condition to a caller: the token it
/// sent is not a cursor of this listing, and the remedy is to start the listing again.
pub const INVALID_TOKEN_MESSAGE: &str = "Invalid pagination token";

/// The field marking a payload that carries the resume identifier WHOLE.
const WHOLE_FORM: &str = "w";

/// The field marking a payload that carries only the identifier's leading characters.
const TRUNCATED_FORM: &str = "t";

/// The longest identifier a token carries whole: the payload is
/// `<key>:<scope>:w:<identifier>`, whose four other fields take
/// `KEY_LENGTH + DIGEST_LENGTH + 4` characters.
const MAX_WHOLE_IDENTIFIER_BYTES: usize = MAX_PAYLOAD_BYTES - KEY_LENGTH - DIGEST_LENGTH - 4;

/// The longest prefix a truncated cursor carries: the payload is
/// `<key>:<scope>:t:<returned>:<digest>:<prefix>`, whose other fields are each bounded
/// above — the scope digest, plus at most two digests, one naming the record the page
/// resumes at and one naming the last record it returned.
const MAX_PREFIX_BYTES: usize = MAX_PAYLOAD_BYTES - KEY_LENGTH - 6 - 3 * DIGEST_LENGTH;

/// The arithmetic above, checked where it cannot go stale: whichever form a cursor takes,
/// every field of its payload fits one payload's worth of bytes, so the hex of that
/// payload is inside the modelled maximum. A bound that holds by construction needs no
/// check on the request path.
const _: () = assert!(
    KEY_LENGTH + DIGEST_LENGTH + 4 + MAX_WHOLE_IDENTIFIER_BYTES <= MAX_PAYLOAD_BYTES
        && KEY_LENGTH + 6 + 3 * DIGEST_LENGTH + MAX_PREFIX_BYTES <= MAX_PAYLOAD_BYTES
);

/// Where a page of record identifiers resumes.
///
/// Built by the store itself ([`FeatureGroupStore::page_identifiers`]) and read back from
/// a token with [`PageCursor::decode`]; nothing else constructs one, so every cursor in
/// flight is one this service minted for a record it holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageCursor {
    /// Where the ordered store is RESUMED: the identifier the next page starts at, or its
    /// leading characters when the identifier is too long for a token to carry whole.
    resume_at: String,
    /// What names the identifier when [`Self::resume_at`] is only its prefix.
    truncated: Option<TruncatedIdentifier>,
}

/// The bounded stand-in for an identifier a token cannot carry whole: two digests, each
/// naming one whole record identifier that shares the prefix the cursor carries.
#[derive(Debug, Clone, PartialEq, Eq)]
struct TruncatedIdentifier {
    /// The digest of the WHOLE identifier the page resumes at, so the resumed walk
    /// recognises the record the cursor names wherever it sorts among the records that
    /// share the prefix.
    digest: String,
    /// The digest of the whole identifier of the LAST record the page RETURNED, when that
    /// record shares the prefix too: where the resumed walk continues from — just past
    /// that record — when the record [`Self::digest`] names is no longer in the group.
    /// `None` when the page returned no record carrying the prefix, in which case the
    /// records of the prefix have none of them been returned yet.
    returned: Option<String>,
}

impl PageCursor {
    /// Where the ordered store is resumed — the whole identifier, or its prefix.
    pub fn resume_at(&self) -> &str {
        &self.resume_at
    }

    /// The opaque token a client resumes this cursor with, scoped to the listing `scope`
    /// names (the feature group whose ordered store the cursor is a position in).
    ///
    /// Hex of the per-process key, the scope, and the cursor's own fields: opaque to a
    /// caller (the modelled `NextToken` promises nothing about its content), carrying no
    /// server state, and — because the only unbounded field is cut to [`MAX_PREFIX_BYTES`] —
    /// never longer than [`MAX_NEXT_TOKEN_LENGTH`], whatever the identifier it resumes at
    /// and whatever the listing it belongs to is called.
    pub fn encode(&self, scope: &str) -> String {
        let key = page_token_key();
        let scope = scope_digest(scope);
        let payload = match &self.truncated {
            None => format!("{key:016x}:{scope}:{WHOLE_FORM}:{}", self.resume_at),
            Some(truncated) => format!(
                "{key:016x}:{scope}:{TRUNCATED_FORM}:{}:{}:{}",
                truncated.returned.as_deref().unwrap_or_default(),
                truncated.digest,
                self.resume_at
            ),
        };
        ::hex::encode(payload.as_bytes())
    }

    /// The cursor `token` names in the listing `scope` names, or `None` when it is not a
    /// token this service minted FOR that listing.
    ///
    /// The scope is part of what a token has to match, so a cursor issued for one feature
    /// group yields nothing when it arrives on another: a page token is a position in the
    /// store of the group that issued it and names no position in any other.
    pub fn decode(token: &str, scope: &str) -> Option<Self> {
        if token.len() > MAX_NEXT_TOKEN_LENGTH {
            return None;
        }
        let payload = String::from_utf8(::hex::decode(token).ok()?).ok()?;
        let fields = payload.strip_prefix(&format!(
            "{:016x}:{}:",
            page_token_key(),
            scope_digest(scope)
        ))?;
        match fields.split_once(':')? {
            (WHOLE_FORM, identifier) => Some(Self {
                resume_at: identifier.to_owned(),
                truncated: None,
            }),
            (TRUNCATED_FORM, rest) => {
                // The prefix is the LAST field, so a prefix holding the separator itself
                // still arrives whole.
                let (returned, rest) = rest.split_once(':')?;
                let (digest, prefix) = rest.split_once(':')?;
                let well_formed = is_digest(digest)
                    && (returned.is_empty() || is_digest(returned))
                    && !prefix.is_empty();
                well_formed.then(|| Self {
                    resume_at: prefix.to_owned(),
                    truncated: Some(TruncatedIdentifier {
                        digest: digest.to_owned(),
                        returned: (!returned.is_empty()).then(|| returned.to_owned()),
                    }),
                })
            }
            _ => None,
        }
    }
}

impl FeatureGroupStore {
    /// One page of this group's record identifiers: at most `page_size` of them from
    /// `cursor` on, and the cursor the NEXT page resumes at when the group holds more.
    ///
    /// Soft-deleted records are listed only when the caller asks for them, and the cursor
    /// handed back names the first record this page did NOT return beside the last record
    /// it did, so the pages of a listing are the group's records in ascending identifier
    /// order, each once — and, when the group stops holding the records a cursor names
    /// mid-listing, still every record the listing had not reached.
    pub fn page_identifiers(
        &self,
        cursor: Option<&PageCursor>,
        include_soft_deleted: bool,
        page_size: usize,
    ) -> (Vec<String>, Option<PageCursor>) {
        let skipped = cursor.map_or(0, |cursor| self.records_to_skip(cursor, include_soft_deleted));
        let mut remaining = self
            .records_from(cursor.map(PageCursor::resume_at))
            .filter(|record| listable(record, include_soft_deleted))
            .skip(skipped);
        let page: Vec<String> = remaining
            .by_ref()
            .take(page_size)
            .map(|record| record.identifier.clone())
            .collect();
        let next = remaining.next().map(|record| record.identifier.clone());
        let next_cursor =
            next.map(|identifier| cursor_at(&identifier, page.last().map(String::as_str)));
        (page, next_cursor)
    }

    /// How many records a resumed walk steps over before the record `cursor` names.
    ///
    /// None for a cursor carrying its identifier whole: the walk simply starts there. For
    /// a truncated one, the records of the prefix ordered before the record the cursor
    /// names, wherever that record now sorts among the records sharing the prefix — found
    /// among ALL of them, whether or not this listing serves them, so a record soft-deleted
    /// since the page that named it is still the record the walk resumes at.
    ///
    /// When the group no longer holds that record at all, the walk resumes just past the
    /// last record the page RETURNED, which the cursor names the same way: every listable
    /// record of the prefix up to and including that one has been served, and every record
    /// above it has not. When the group holds neither record, nothing the cursor names is
    /// left to resume at and the walk starts at the first record of the prefix: a listing
    /// that repeats an identifier it already served is wrong in a way a caller can see and
    /// resume from, while one that steps over an identifier it never served is not.
    ///
    /// The search reaches only the records that CARRY the prefix, of which one group holds
    /// at most [`super::MAX_RECORDS_PER_GROUP`], and only for a cursor whose identifier a
    /// token cannot carry whole: a listing of identifiers short enough to travel in a
    /// token digests nothing at all.
    fn records_to_skip(&self, cursor: &PageCursor, include_soft_deleted: bool) -> usize {
        let Some(truncated) = &cursor.truncated else {
            return 0;
        };
        // How many records of the prefix this listing serves and the walk has already
        // passed, and — once the walk meets the last record the page returned — how many
        // of them the resumed page starts after.
        let mut passed = 0;
        let mut past_last_returned = None;
        for record in self.prefix_records(&cursor.resume_at) {
            let digest = identifier_digest(&record.identifier);
            if digest == truncated.digest {
                return passed;
            }
            let served = usize::from(listable(record, include_soft_deleted));
            if truncated.returned.as_deref() == Some(digest.as_str()) {
                past_last_returned = Some(passed + served);
            }
            passed += served;
        }
        past_last_returned.unwrap_or(0)
    }

    /// Every record whose identifier CARRIES `prefix`, in ascending identifier order.
    ///
    /// The ordered store is resumed at the prefix itself and left as soon as an identifier
    /// stops carrying it, so this reaches neither the records ordered before the prefix nor
    /// the records above the ones sharing it.
    fn prefix_records<'a>(
        &'a self,
        prefix: &'a str,
    ) -> impl Iterator<Item = &'a StoredRecord> + 'a {
        self.records_from(Some(prefix))
            .take_while(move |record| record.identifier.starts_with(prefix))
    }
}

/// The cursor for the identifier a page stopped at — the first record it did not return —
/// beside `last_returned`, the last identifier the page DID return.
///
/// An identifier a token can carry whole becomes the resume point itself; a longer one is
/// named by its leading characters — cut to the room a payload has through the crate's one
/// statement of that cut ([`super::leading_characters`]) — and the digest of the whole
/// identifier, plus the digest
/// of the last identifier the page returned whenever that identifier carries the same
/// leading characters. Only a record of the SAME prefix is named: a last-returned record
/// ordered before the prefix needs no naming, because the records of the prefix have then
/// none of them been returned and the resumed walk starts at the first of them.
fn cursor_at(identifier: &str, last_returned: Option<&str>) -> PageCursor {
    if identifier.len() <= MAX_WHOLE_IDENTIFIER_BYTES {
        return PageCursor {
            resume_at: identifier.to_owned(),
            truncated: None,
        };
    }
    let prefix = super::leading_characters(identifier, MAX_PREFIX_BYTES);
    PageCursor {
        resume_at: prefix.to_owned(),
        truncated: Some(TruncatedIdentifier {
            digest: identifier_digest(identifier),
            returned: last_returned
                .filter(|returned| returned.starts_with(prefix))
                .map(identifier_digest),
        }),
    }
}

/// Whether a listing serves this record: a soft-deleted record only when the caller asked
/// for it ("If set to true, the result includes records that have been soft deleted").
fn listable(record: &StoredRecord, include_soft_deleted: bool) -> bool {
    include_soft_deleted || !record.soft_deleted
}

/// The digest that names one whole record identifier inside a truncated cursor, from the
/// maintained SHA-256 implementation.
fn identifier_digest(identifier: &str) -> String {
    ::hex::encode(Sha256::digest(identifier.as_bytes()))
}

/// The digest that binds a token to the listing it was issued for.
///
/// A digest rather than the scope itself, so one bounded field carries a scope of any
/// length and the payload's arithmetic stays the arithmetic asserted above — and so no
/// character a scope may hold can be read as a field separator.
fn scope_digest(scope: &str) -> String {
    ::hex::encode(Sha256::digest(scope.as_bytes()))
}

/// Whether one field of a decoded payload is a digest this module could have written.
fn is_digest(field: &str) -> bool {
    field.len() == DIGEST_LENGTH && field.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// The per-process key every page token this service issues carries.
///
/// Derived once at first use from `RandomState`, which the standard library seeds randomly
/// per process, so a caller cannot mint a cursor: only a token this emulator issued
/// decodes. It is only a cursor — no authorization decision rides on it — so a 64-bit
/// marker is enough, and it deliberately does not survive a restart, exactly as a page
/// token should not.
fn page_token_key() -> u64 {
    static KEY: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *KEY.get_or_init(|| {
        use std::hash::{BuildHasher, Hasher};
        let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
        hasher.write(b"ListRecords page token");
        hasher.finish()
    })
}
