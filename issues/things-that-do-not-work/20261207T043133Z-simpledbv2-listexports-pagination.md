Issue-Severity: MEDIUM
Issue-Gap-Class: pagination
Issue-Commit: 77ebd325a3bd45e47ba9135ff434e01a99e7ca24

# ListExports honours a nextToken a caller can mint itself, while the crate's sibling enumeration authenticates its tokens

_Filed: 2026-12-07T04:31:33Z_
_Operation: ListExports | Class: pagination_

> _Note: this issue was identified against the code base at commit `77ebd325a3bd45e47ba9135ff434e01a99e7ca24`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`ListExports` claims to refuse any `nextToken` this service did not issue, but its token is a hand-rolled, unauthenticated hex of `"<offset>.<digest>"` where the digest is a plain SHA-256 prefix of a publicly known string (`b"all"` for an unfiltered enumeration, `b"domain:" + <filter>` otherwise). Any caller can compute that digest and hex-encode an arbitrary offset, and `decode_page_token` will accept it as long as the offset is in `1..=export_count`, so the service continues an enumeration at a position it never offered (silently skipping records of the page the caller never received).

The same crate already has the opposite, authenticated mechanism for its other enumeration: the store holds a `PageTokenKey` whose documentation says it exists "so no caller can name a position in the domain enumeration that this store did not hand it", and `ListDomains` mints and verifies its cursor through it. `ListExports` needs the same property — its own handler comment asserts it — but does not call those helpers.

## Evidence

The claim — services/service-com-amazonaws-simpledbv2-simpledbv2/src/ops/list_exports.rs:214-218:
```
        // The token names how far into the creation order the previous page got, and
        // which filter it got there under. A token this service did not issue — one
        // naming a position the store no longer has, or one issued under a different
        // filter, ... — is the modelled `InvalidNextTokenException`
```
The unauthenticated implementation — src/state.rs:811-840 and 851-861:
```
pub fn encode_page_token(offset: usize, domain_filter: Option<&str>) -> String {
    ::hex::encode(format!("{offset}.{}", page_token_filter_digest(domain_filter)))
}
...
    offset.parse::<usize>().ok().filter(|offset| *offset > 0 && *offset <= export_count)
...
fn page_token_filter_digest(domain_filter: Option<&str>) -> String {
    ... match domain_filter { Some(domain) => { hasher.update(b"domain:"); hasher.update(domain.as_bytes()); } None => hasher.update(b"all") }
    ::hex::encode(hasher.finalize())[..PAGE_TOKEN_DIGEST_LEN].to_string()
}
```
The sibling path in this crate that does authenticate — src/state.rs:390-393:
```
    /// The secret this store's `ListDomains` continuation tokens are authenticated
    /// under, so no caller can name a position in the domain enumeration that this
    /// store did not hand it.
    page_token_key: ::service_common::page_tokens::PageTokenKey,
```
and src/state/simpledb_domains.rs:299-313:
```
    /// The cursor travels inside the token, authenticated under this store's own secret
    /// ([`::service_common::page_tokens`]) ... A caller cannot produce the authenticator for a cursor of
    /// its own, so the only positions this enumeration honours are the ones it offered.
    pub fn domain_page_token(&self, last_name: &str) -> String { ::hex::encode(self.page_token_key.mint(last_name)) }
    pub fn domain_page_cursor(&self, token: &str) -> Option<String> { self.page_token_key.cursor_of(&::hex::decode(token).ok()?) }
```
Tests only cover unparseable/garbage tokens and cross-filter reuse (tests/all/domain_export_lifecycle.rs:936-975 and 977-1039); none offers a self-minted well-formed token.

## Steps to Reproduce

1. Create a domain and call StartDomainExport three times so the store holds three exports.
2. Compute the unfiltered filter digest the crate uses: the first 8 hex characters of SHA-256(b"all").
3. Hex-encode the string "2.<that digest>" — a value this service never handed out.
4. Call ListExports with `{"nextToken": "<that hex>"}`: instead of the `InvalidNextTokenException` the handler comment promises for a token the service did not issue, the call returns HTTP 200 and a page starting at offset 2, skipping the first two records.
5. Compare with the 2009-04-15 `ListDomains` path, where a self-minted token cannot pass `domain_page_cursor` because it is authenticated under the store's `PageTokenKey`.
