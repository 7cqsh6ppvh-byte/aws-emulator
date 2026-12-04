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
//! is this service's own: the SCOPE a token is bound to.
//!
//! The cursor and that scope travel SEALED under the store's key
//! ([`::service_common::page_tokens::sealed_page_token`]), so a name, an id or a Region
//! inside a cursor is readable by the store that minted it and by nobody else: a paging
//! cursor a client logs, compares or passes on carries no catalog identity at all.
//!
//! What that sealed cursor travels AS is the form this service's continuation tokens are
//! recorded in: base64 over a JSON document ([`CURSOR_MEMBER`]). Glue's own paginated reads
//! hand out a token of exactly that form — the corpus records one whose base64 decodes to a
//! JSON document opening `{"expiration":{` — so a client that budgets, redacts or stores a
//! Glue continuation token sees the alphabet and the length class it sees against the
//! service. The document's content is the service's own and is read by nothing but this
//! module.

pub use ::service_common::page_tokens::PageTokenKey;

/// What separates a token's scope from the position inside it: a control character, which
/// no name, id or Region this service's scopes are built from can contain (every catalog,
/// database, table and job name is drawn from `NameString`, whose pattern admits no
/// character below `\u{0020}`).
const CURSOR_SEPARATOR: char = '\u{1e}';

/// What separates the parts of a scope from each other, for the same reason.
const SCOPE_SEPARATOR: char = '\u{1f}';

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

/// The member of a token's document that carries the sealed position: the only thing one of
/// this store's tokens says, and nothing a client reads.
const CURSOR_MEMBER: &str = "cursor";

/// The `NextToken` a listing in `scope` hands back for `cursor`, the position the next page
/// resumes from.
///
/// Base64 over a JSON document carrying the SEALED scope and cursor: the recorded form of
/// this service's continuation tokens, and one word of URL- and log-safe text that discloses
/// neither the resource being paged nor the record the page stopped at.
#[must_use]
pub fn encode_page_token(key: &PageTokenKey, scope: &str, cursor: &str) -> String {
    let sealed = ::service_common::page_tokens::sealed_page_token(
        key,
        &format!("{scope}{CURSOR_SEPARATOR}{cursor}"),
    );
    ::aws_smithy_types::base64::encode(
        ::serde_json::json!({ CURSOR_MEMBER: sealed }).to_string(),
    )
}

/// The position `token` names for a listing in `scope`, or `None` for any value this store
/// did not mint for that scope: a value that is not base64 over one of this store's token
/// documents, one whose seal this store's key does not open, and one minted for another
/// listing or another resource.
#[must_use]
pub fn decode_page_token(key: &PageTokenKey, scope: &str, token: &str) -> Option<String> {
    let document = ::aws_smithy_types::base64::decode(token).ok()?;
    let document: ::serde_json::Value = ::serde_json::from_slice(&document).ok()?;
    let sealed = document.get(CURSOR_MEMBER)?.as_str()?;
    let minted = ::service_common::page_tokens::sealed_page_cursor(key, sealed)?;
    let (minted_scope, cursor) = minted.split_once(CURSOR_SEPARATOR)?;
    (minted_scope == scope).then(|| cursor.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A cursor round-trips under the key and the scope that minted it, and under nothing
    /// else: another scope, another store's key, and a value a caller assembled all name no
    /// position.
    #[test]
    fn a_cursor_round_trips_only_under_its_own_key_and_scope() {
        let key = PageTokenKey::new();
        let another_store = PageTokenKey::new();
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
            let token = encode_page_token(&key, &scope, cursor);
            assert_eq!(
                decode_page_token(&key, &scope, &token).as_deref(),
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
                    decode_page_token(&key, other, &token),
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
                    let token = encode_page_token(&key, &scope, "a");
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
                decode_page_token(&key, &scope, &forged),
                None,
                "case {case}: a value this store did not mint must name no position"
            );
        }
    }

    /// A token is BASE64 over a JSON document — the recorded form of this service's
    /// continuation tokens — and discloses neither the resource being paged nor the position
    /// it stopped at, in its own rendering or in the bytes it renders.
    #[test]
    fn a_token_is_base64_over_a_document_that_discloses_nothing() {
        /// How many characters a value has to be before finding it inside base64 text says
        /// anything: a short run of base64 characters occurs in any rendering by chance,
        /// while a word does not.
        const MEANINGFUL_DISCLOSURE: usize = 4;

        let key = PageTokenKey::new();
        // The parts a catalog listing's scope and cursor are built from: the catalog id,
        // the database, and the table a page stopped at.
        let catalog_id = "000000000000";
        let database = "sales_warehouse";
        let scope = listing_scope("GetTables", &[catalog_id, database]);

        for cursor in ["", "a", "cloudfront_access_logs", "orders_2026"] {
            let token = encode_page_token(&key, &scope, cursor);
            let bytes = ::aws_smithy_types::base64::decode(&token).unwrap_or_else(|error| {
                panic!("case {cursor:?}: a token must be base64, got {token:?} ({error})")
            });
            let document: ::serde_json::Value = ::serde_json::from_slice(&bytes)
                .unwrap_or_else(|error| {
                    panic!("case {cursor:?}: a token's bytes must be a JSON document ({error})")
                });
            assert!(
                document.get(CURSOR_MEMBER).and_then(::serde_json::Value::as_str).is_some(),
                "case {cursor:?}: the document carries the sealed position, got {document}"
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
        }
    }
}
