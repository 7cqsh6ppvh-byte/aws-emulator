// SPDX-License-Identifier: CC0-1.0

//! The continuation token a paginated listing of this service hands out, and how it tells
//! one it ISSUED from one a caller assembled.
//!
//! A `NextToken` is an OPAQUE string: the position it names travels inside it, so the
//! token carries nothing a client is meant to read and nothing a client can write. Two
//! properties follow, and both are what a listing needs:
//!
//! * the token discloses no stored record — a cursor spelled as the last NAME on the page
//!   puts catalog contents into a value clients log, compare and pass around; and
//! * a token this store did not mint names no position at all, so it is refused instead of
//!   silently restarting or skipping an enumeration. That covers a value a caller built, a
//!   value another store minted (another emulator process, a restarted one), and a token
//!   minted for a DIFFERENT listing or a different request scope — a cursor spelled as a
//!   plain name is portable across the databases, catalogs and Regions whose listings
//!   happen to hold that name, which no real continuation token is.
//!
//! The authenticator over the cursor is the workspace's one reading of a page token
//! ([`::service_common::page_tokens::PageTokenKey`]), under a secret this store draws from
//! the system's randomness when it is created and never reveals. This module adds only what
//! is this service's own: the SCOPE a token is bound to, the PAGE SIZE the listing it
//! continues was started with, and the instant the token stops being honoured.
//!
//! The cursor, that scope and that page size travel SEALED under the store's key
//! ([`::service_common::page_tokens::sealed_page_token`]), so a name, an id or a Region
//! inside a cursor is readable by the store that minted it and by nobody else: a paging
//! cursor a client logs, compares or passes on carries no catalog identity at all.
//!
//! What that sealed cursor travels AS is the form this service's continuation tokens are
//! recorded in: base64 over a JSON document whose first member is the token's own
//! [`EXPIRATION_MEMBER`] — the corpus records a Glue continuation token whose base64 decodes
//! to a JSON document opening `{"expiration":{` — so a client that budgets, redacts or stores
//! a Glue continuation token sees the alphabet, the length class and the document form it
//! sees against the service. What that document says is the service's own and is read by
//! nothing but this module.
//!
//! The expiration is the instant THIS STORE stops honouring the tokens it sealed
//! ([`PageTokens::expires_at`]), so it is a statement a caller can act on and not a
//! decoration: a token handed back after it names no position, exactly as a value this store
//! never minted does.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub use ::service_common::page_tokens::PageTokenKey;

/// What separates a token's scope from the parts that follow it inside the sealed payload: a
/// control character, which no name, id or Region this service's scopes are built from can
/// contain (every catalog, database, table and job name is drawn from `NameString`, whose
/// pattern admits no character below `\u{0020}`).
const CURSOR_SEPARATOR: char = '\u{1e}';

/// What separates the parts of a scope from each other, for the same reason.
const SCOPE_SEPARATOR: char = '\u{1f}';

/// How long the tokens one store seals are honoured for.
///
/// CHOSEN, not documented: Glue publishes no lifetime for a continuation token, and the
/// recorded token carries an expiration of its own, so this is the emulator's own span — long
/// enough that no caller walking a listing is ever cut off part way through it, and short
/// enough that a token kept from one run of a client to the next is refused rather than
/// resumed.
///
/// It is the KEY's lifetime, counted from the instant the store was created, rather than one
/// per token: a token is honoured while the key that sealed it is, so every token this store
/// mints states the same instant and one position of one listing always travels as the same
/// token — which is what a reporting operation owes a client that reads it twice. A token
/// minted shortly before that instant therefore has the rest of the key's life and no more.
pub const PAGE_TOKEN_LIFETIME: Duration = Duration::from_secs(24 * 60 * 60);

/// The secret one store's continuation tokens are sealed under, and the instant it stops
/// honouring them.
///
/// `Copy`, exactly as the key it holds is, so a read can take it off its store and go on to
/// borrow the records it is about to report in the same call. Its `Debug` carries no key
/// material, because the key's own does not.
#[derive(Clone, Copy, Debug)]
pub struct PageTokens {
    /// The secret the cursor and its scope are sealed under.
    key: PageTokenKey,
    /// The instant this store stops honouring the tokens it sealed: the instant the store
    /// was created plus [`PAGE_TOKEN_LIFETIME`]. Reported inside every token this store
    /// mints, and compared with the instant of the call that hands one back.
    pub expires_at: SystemTime,
}

impl PageTokens {
    /// A fresh key, drawn from the system's randomness, whose tokens are honoured for
    /// [`PAGE_TOKEN_LIFETIME`] from now.
    #[must_use]
    pub fn new() -> Self {
        let now = SystemTime::now();
        Self {
            key: PageTokenKey::new(),
            expires_at: now.checked_add(PAGE_TOKEN_LIFETIME).unwrap_or(now),
        }
    }

    /// Whether a token this store sealed is still honoured at `at`.
    #[must_use]
    pub fn honours_tokens_at(&self, at: SystemTime) -> bool {
        at < self.expires_at
    }
}

impl Default for PageTokens {
    /// The store's own field is defaulted, so this draws a key exactly as [`Self::new`] does.
    fn default() -> Self {
        Self::new()
    }
}

/// The scope a listing's tokens are bound to: the operation that minted them, then the
/// resource whose contents it was enumerating.
///
/// A token is honoured only against the scope it was minted for, so a continuation of one
/// listing can never resume another: `within` names the parts of the request that decide
/// WHICH set is being paged (the catalog and database of a table listing, the Region of a
/// job listing), each as the store keys it.
#[must_use]
pub fn listing_scope(operation: &str, within: &[&str]) -> String {
    let mut scope = String::from(operation);
    for part in within {
        scope.push(SCOPE_SEPARATOR);
        scope.push_str(part);
    }
    scope
}

/// The member of a token's document that carries the instant the token stops being honoured,
/// and the FIRST member of that document: the form this service's tokens are recorded in.
const EXPIRATION_MEMBER: &str = "expiration";

/// The seconds of that instant since the epoch, as the document states it.
const EXPIRATION_SECONDS_MEMBER: &str = "seconds";

/// The nanoseconds within that second, as the document states it.
const EXPIRATION_NANOS_MEMBER: &str = "nanos";

/// The member of a token's document that carries the sealed position: the only other thing
/// one of this store's tokens says, and nothing a client reads.
const POSITION_MEMBER: &str = "position";

/// Where one page of a listing resumes: the cursor the next page starts after, and the page
/// size the listing it continues was started with, where that listing named one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PagePosition {
    /// The position the next page resumes after, as the listing that minted the token spells
    /// its cursors.
    pub cursor: String,
    /// The page size the request that STARTED this listing asked for, or `None` where it
    /// asked for none — so a continuation that names no page size of its own is served pages
    /// of the size the listing has been serving all along.
    pub page_size: Option<i32>,
}

/// The `NextToken` a listing in `scope` hands back for `cursor`, the position the next page
/// resumes from.
///
/// Base64 over the document this service's tokens travel in, carrying the SEALED scope and
/// cursor: one word of URL- and log-safe text that discloses neither the resource being paged
/// nor the record the page stopped at.
#[must_use]
pub fn encode_page_token(tokens: &PageTokens, scope: &str, cursor: &str) -> String {
    encode_page_token_for_page(tokens, scope, cursor, None)
}

/// The same, for a listing whose page SIZE is part of the position: a continuation that names
/// no `MaxResults` of its own is served pages of `page_size`, the size the listing was started
/// with, so the sequence of pages a client walks is the one it asked for.
#[must_use]
pub fn encode_page_token_for_page(
    tokens: &PageTokens,
    scope: &str,
    cursor: &str,
    page_size: Option<i32>,
) -> String {
    let page_size = page_size.map(|size| size.to_string()).unwrap_or_default();
    let sealed = ::service_common::page_tokens::sealed_page_token(
        &tokens.key,
        &format!("{scope}{CURSOR_SEPARATOR}{page_size}{CURSOR_SEPARATOR}{cursor}"),
    );
    let expires_at = tokens
        .expires_at
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    ::aws_smithy_types::base64::encode(
        ::serde_json::json!({
            EXPIRATION_MEMBER: {
                EXPIRATION_SECONDS_MEMBER: expires_at.as_secs(),
                EXPIRATION_NANOS_MEMBER: expires_at.subsec_nanos(),
            },
            POSITION_MEMBER: sealed,
        })
        .to_string(),
    )
}

/// The position `token` names for a listing in `scope`, or `None` for any value this store
/// does not honour: a value that is not base64 over one of this store's token documents, one
/// whose seal this store's key does not open, one minted for another listing or another
/// resource, and one this store no longer honours ([`PageTokens::expires_at`]).
#[must_use]
pub fn decode_page_token(tokens: &PageTokens, scope: &str, token: &str) -> Option<String> {
    decode_page_position(tokens, scope, token).map(|position| position.cursor)
}

/// The same, answering the page size the token carries beside the cursor — for a listing that
/// serves a continuation naming no `MaxResults` the page size the listing was started with.
#[must_use]
pub fn decode_page_position(
    tokens: &PageTokens,
    scope: &str,
    token: &str,
) -> Option<PagePosition> {
    if !tokens.honours_tokens_at(SystemTime::now()) {
        return None;
    }
    let document = ::aws_smithy_types::base64::decode(token).ok()?;
    let document: ::serde_json::Value = ::serde_json::from_slice(&document).ok()?;
    let sealed = document.get(POSITION_MEMBER)?.as_str()?;
    let minted = ::service_common::page_tokens::sealed_page_cursor(&tokens.key, sealed)?;
    let mut parts = minted.splitn(3, CURSOR_SEPARATOR);
    let minted_scope = parts.next()?;
    let page_size = parts.next()?;
    let cursor = parts.next()?;
    if minted_scope != scope {
        return None;
    }
    Some(PagePosition {
        cursor: cursor.to_string(),
        page_size: page_size.parse().ok(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A cursor round-trips under the key and the scope that minted it, and under nothing
    /// else: another scope, another store's key, and a value a caller assembled all name no
    /// position.
    #[test]
    fn a_cursor_round_trips_only_under_its_own_key_and_scope() {
        let tokens = PageTokens::new();
        let another_store = PageTokens::new();
        let scope = listing_scope("GetTables", &["123456789012", "sales"]);
        let other_scopes = [
            listing_scope("GetTables", &["123456789012", "marketing"]),
            listing_scope("GetTables", &["210987654321", "sales"]),
            listing_scope("GetTables", &["123456789012"]),
            listing_scope("ListJobs", &["123456789012", "sales"]),
        ];

        // Cursors spanning the positions a listing of this service names: a short name, a
        // long one, one holding the separators themselves, and the empty position.
        for cursor in ["", "a", "cloudfront_access_logs", "a\u{1f}b\u{1e}c"] {
            let token = encode_page_token(&tokens, &scope, cursor);
            assert_eq!(
                decode_page_token(&tokens, &scope, &token).as_deref(),
                Some(cursor),
                "case {cursor:?}: a minted token must name its own cursor"
            );
            assert_eq!(
                decode_page_token(&another_store, &scope, &token),
                None,
                "case {cursor:?}: another store's key must not decode this token"
            );
            for other in &other_scopes {
                assert_eq!(
                    decode_page_token(&tokens, other, &token),
                    None,
                    "case {cursor:?}: a token minted for {scope:?} must not decode in \
                     {other:?}"
                );
            }
        }

        // Values a caller could assemble, none of which this store minted.
        for (case, forged) in [
            ("a plain name", "cloudfront_access_logs".to_string()),
            ("empty", String::new()),
            ("not base64", "!!!!".to_string()),
            (
                "a minted token with its last character dropped",
                {
                    let token = encode_page_token(&tokens, &scope, "a");
                    token[..token.len() - 1].to_string()
                },
            ),
            (
                "the shape of a token, all zero",
                ::aws_smithy_types::base64::encode(vec![
                    0_u8;
                    ::service_common::page_tokens::AUTHENTICATOR_BYTES + 4
                ]),
            ),
        ] {
            assert_eq!(
                decode_page_token(&tokens, &scope, &forged),
                None,
                "case {case}: a value this store did not mint must name no position"
            );
        }
    }

    /// The page size a listing was started with travels inside its tokens, so a continuation
    /// that names none is served the size the listing has been serving.
    #[test]
    fn a_token_carries_the_page_size_its_listing_was_started_with() {
        let tokens = PageTokens::new();
        let scope = listing_scope("GetTables", &["123456789012", "sales"]);

        // The sizes a catalog getter is started with: the smallest page, one in the middle,
        // the largest it serves, and no page size at all.
        for page_size in [Some(1), Some(42), Some(1_000), None] {
            let token = encode_page_token_for_page(&tokens, &scope, "orders", page_size);
            assert_eq!(
                decode_page_position(&tokens, &scope, &token),
                Some(PagePosition {
                    cursor: "orders".to_string(),
                    page_size,
                }),
                "case {page_size:?}: a token must name the position and the page size it was \
                 minted for"
            );
        }
    }

    /// A token is BASE64 over a document opening on its expiration — the recorded form of
    /// this service's continuation tokens — discloses neither the resource being paged nor
    /// the position it stopped at, and is refused once the store no longer honours it.
    #[test]
    fn a_token_is_base64_over_a_document_that_discloses_nothing() {
        /// How many characters a value has to be before finding it inside base64 text says
        /// anything: a short run of base64 characters occurs in any rendering by chance,
        /// while a word does not.
        const MEANINGFUL_DISCLOSURE: usize = 4;

        let tokens = PageTokens::new();
        // The parts a catalog listing's scope and cursor are built from: the catalog id,
        // the database, and the table a page stopped at.
        let catalog_id = "000000000000";
        let database = "sales_warehouse";
        let scope = listing_scope("GetTables", &[catalog_id, database]);

        for cursor in ["", "a", "cloudfront_access_logs", "orders_2026"] {
            let token = encode_page_token(&tokens, &scope, cursor);
            let bytes = ::aws_smithy_types::base64::decode(&token).unwrap_or_else(|error| {
                panic!("case {cursor:?}: a token must be base64, got {token:?} ({error})")
            });
            let rendered = String::from_utf8(bytes.clone()).unwrap_or_else(|error| {
                panic!("case {cursor:?}: a token's bytes must be text ({error})")
            });
            assert!(
                rendered.starts_with(&format!("{{\"{EXPIRATION_MEMBER}\":{{")),
                "case {cursor:?}: a token's document must open on its expiration, got \
                 {rendered}"
            );
            let document: ::serde_json::Value = ::serde_json::from_slice(&bytes)
                .unwrap_or_else(|error| {
                    panic!("case {cursor:?}: a token's bytes must be a JSON document ({error})")
                });
            assert!(
                document
                    .get(POSITION_MEMBER)
                    .and_then(::serde_json::Value::as_str)
                    .is_some(),
                "case {cursor:?}: the document carries the sealed position, got {document}"
            );
            assert_eq!(
                document
                    .get(EXPIRATION_MEMBER)
                    .and_then(|expiration| expiration.get(EXPIRATION_SECONDS_MEMBER))
                    .and_then(::serde_json::Value::as_u64),
                Some(
                    tokens
                        .expires_at
                        .duration_since(UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_secs()
                ),
                "case {cursor:?}: the document states when the token stops being honoured, \
                 got {document}"
            );
            for secret in ["GetTables", catalog_id, database, cursor] {
                // A word of several characters cannot appear in the rendering or in the
                // document by chance, where a single character can.
                if secret.len() < MEANINGFUL_DISCLOSURE {
                    continue;
                }
                assert!(
                    !token.contains(secret),
                    "case {cursor:?}: a token must not disclose {secret:?}, got {token:?}"
                );
                assert!(
                    !bytes
                        .windows(secret.len())
                        .any(|window| window == secret.as_bytes()),
                    "case {cursor:?}: a token's bytes must not disclose {secret:?}"
                );
            }

            // Past the instant the store honours its tokens to, the very same value names no
            // position: the expiration the token states is one the store enforces.
            let expired = PageTokens {
                expires_at: SystemTime::now()
                    .checked_sub(Duration::from_secs(1))
                    .unwrap_or(UNIX_EPOCH),
                ..tokens
            };
            assert_eq!(
                decode_page_token(&expired, &scope, &token),
                None,
                "case {cursor:?}: a token the store no longer honours must name no position"
            );
        }
    }
}
