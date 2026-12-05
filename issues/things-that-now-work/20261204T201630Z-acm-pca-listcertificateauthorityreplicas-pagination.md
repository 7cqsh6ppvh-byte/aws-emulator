Issue-Severity: MEDIUM
Issue-Gap-Class: pagination
Issue-Commit: 106578032ca36eb42cecd376837306e21cce8a8f

# ListCertificateAuthorityReplicas accepts a NextToken it never issued and silently restarts the listing

_Filed: 2026-12-04T20:16:30Z_
_Operation: ListCertificateAuthorityReplicas | Class: pagination_

> _Note: this issue was identified against the code base at commit `106578032ca36eb42cecd376837306e21cce8a8f`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

The replica listing rolls its own `NextToken` codec that is only a hex encoding of the resume key, with no listing stamp. The crate already owns a stamped codec (`crate::state::encode_page_token` / `decode_page_token`) whose whole purpose is that "a token one listing issued cannot resume another", and the sibling `ListCertificateAuthorities` handler calls it for exactly the reason stated in its own comment. `decode_next_token` here only requires that the token be valid hex that decodes to non-empty UTF-8, so ANY token minted by another listing of this same service (or any hex-encoded text a caller invents) is accepted as a replica cursor.

The consequence is the one the sibling handler's comment forbids: the cursor is then compared against replica Regions with `replica.region.as_deref().unwrap_or_default() > cursor`, and for a foreign cursor such as the one `encode_page_token("another-listing", arn)` produces (`"another-listing\u{1f}arn:aws:acm-pca:..."`) every Region sorts after it, so `start` is 0 and the handler answers the FIRST page again instead of `InvalidNextTokenException`. A caller that resumes with the wrong listing's token loops over page one instead of being told the token is invalid.

## Evidence

The rule, stated in this crate and applied by the sibling handler — services/service-com-amazonaws-acmpca-acmprivateca/src/ops/list_certificate_authorities.rs:172-182:
```
        // A cursor is one of THIS listing's own tokens or it is not a cursor at all: a
        // token this service did not issue is refused, never read as "start again from
        // the beginning", which would silently serve the first page to a caller that
        // asked to resume.
        let resume_from = match input.next_token.as_deref() {
            Some(token) => Some(
                crate::state::decode_page_token(
                    crate::state::LISTING_CERTIFICATE_AUTHORITIES,
                    token,
                )
                .ok_or_else(invalid_next_token)?,
```
The helper it calls — src/state.rs:566-580:
```
/// Hex-encoded so the token is opaque to the caller and carries an ARN's `:` and `/`
/// safely, and stamped with the listing so a token one listing issued cannot resume
/// another.
pub fn encode_page_token(listing: &str, key: &str) -> String { ... }
/// The key a cursor of `listing` resumes at, or `None` when `token` is not one this
/// service issued for that listing — which the caller answers with
/// `InvalidNextTokenException` rather than by restarting the listing.
pub fn decode_page_token(listing: &str, token: &str) -> Option<String> {
    let decoded = String::from_utf8(::hex::decode(token).ok()?).ok()?;
    let (stamped, key) = decoded.split_once(PAGE_TOKEN_SEPARATOR)?;
    (stamped == listing && !key.is_empty()).then(|| key.to_string())
}
```
The handler that skips it — src/ops/list_certificate_authority_replicas.rs:264-292:
```
fn encode_next_token(region: &str) -> String {
    ::hex::encode(region)
}
...
fn decode_next_token(token: &str) -> Result<String, ListCertificateAuthorityReplicasError> {
    ...
    let bytes = ::hex::decode(token).map_err(|_| invalid())?;
    let region = String::from_utf8(bytes).map_err(|_| invalid())?;
    if region.is_empty() {
        return Err(invalid().into());
    }
    Ok(region)
}
```
and the resume that then restarts the page — src/ops/list_certificate_authority_replicas.rs:217-223:
```
        let start = match resume_after.as_deref() {
            None => 0,
            Some(cursor) => ordered
                .iter()
                .position(|replica| replica.region.as_deref().unwrap_or_default() > cursor)
                .unwrap_or(ordered.len()),
        };
```
Test coverage proves the rule is pinned for the sibling and never checked here. tests/all/certificate_authority_listing.rs:229-232 pins the refusal:
```
        (
            "a cursor stamped with another listing",
            encode_page_token("permissions", &created[0]),
        ),
```
and tests/all/refusal_message_text.rs:418-420 claims to cover "Every paginated listing of this service, crossed with the ways a `NextToken` fails to be one of its cursors" while its table holds only three of the five — refusal_message_text.rs:441 `let listings: [(&str, Value); 3] = [` (ListCertificateAuthorities, ListTags, ListPermissions), with the row refusal_message_text.rs:466 `("a cursor of another listing", encode_page_token("another-listing", &arn)),` never exercised against this operation.

## Steps to Reproduce

1. Create an ACTIVE multi-Region primary CA and create two replicas of it so that ListCertificateAuthorityReplicas has more than one page at MaxResults=1.
2. Call ListCertificateAuthorityReplicas with MaxResults=1 and no NextToken; note the first replica reported.
3. Call ListCertificateAuthorityReplicas with a NextToken that this listing never minted but that is well-formed hex of non-empty text — e.g. the value `encode_page_token("another-listing", ca_arn)` the crate's own test uses, or any ListPermissions/ListTags token.
4. Observe HTTP 200 with the FIRST page repeated instead of InvalidNextTokenException, while the same token handed to ListCertificateAuthorities (or ListPermissions/ListTags) is refused with InvalidNextTokenException.
