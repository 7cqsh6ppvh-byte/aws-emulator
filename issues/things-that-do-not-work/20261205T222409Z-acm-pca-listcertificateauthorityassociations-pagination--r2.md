Issue-Severity: MEDIUM
Issue-Gap-Class: pagination
Issue-Commit: e89ba01db85cb4ae004e69a1cec20db2bcf3fb79

# ListCertificateAuthorityAssociations NextToken is not bound to the CA it was issued for, so another CA's cursor silently cuts the listing

_Filed: 2026-12-05T22:24:09Z_
_Operation: ListCertificateAuthorityAssociations | Class: pagination_

> _Note: this issue was identified against the code base at commit `e89ba01db85cb4ae004e69a1cec20db2bcf3fb79`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

The continuation token this listing mints carries only the LISTING name and the associated-resource ARN the page stopped at; the certificate authority whose associations were being paged is not part of the token and is not checked on decode. A token minted while paging CA A's associations is therefore accepted when it is handed to `ListCertificateAuthorityAssociations` for CA B: `decode_page_token` only compares the stamped listing name, so the handler resumes B's associations strictly after A's cursor key and silently drops every association of B whose resource ARN sorts at or below it (frequently all of them, i.e. a 200 with an empty `Associations` list) instead of answering the `InvalidNextTokenException` the operation models.

The sibling per-CA listing in this same crate, `ListTags`, puts the CA's ARN inside its token for exactly this reason and refuses a token issued for another CA; that refusal is pinned by a test. The shared helper's own doc states only the weaker guarantee it implements ("a token one listing issued cannot resume another"), which is sufficient for the account-wide `ListCertificateAuthorities` but not for a listing whose items belong to one CA.

## Evidence

The decode checks nothing but the listing name — `services/service-com-amazonaws-acmpca-acmprivateca/src/ops/list_certificate_authority_associations.rs:176-189`:
```
        // A cursor is one of THIS listing's own tokens or it is not a cursor at all: a
        // token this service did not issue for this listing — another listing's cursor
        // among them — is refused, never read as "start again from the beginning", which
        // would silently serve a page to a caller that asked to resume elsewhere.
        let resume_after = match input.next_token.as_deref() {
            Some(token) => Some(
                crate::state::decode_page_token(
                    crate::state::LISTING_CERTIFICATE_AUTHORITY_ASSOCIATIONS,
                    token,
                )
                .ok_or_else(invalid_next_token)?,
            ),
            None => None,
        };
```
The shared helper, which stamps the listing and nothing else — `src/state.rs:572-589`:
```
/// Hex-encoded so the token is opaque to the caller and carries an ARN's `:` and `/`
/// safely, and stamped with the listing so a token one listing issued cannot resume
/// another.
pub fn encode_page_token(listing: &str, key: &str) -> String {
    ::hex::encode(format!("{listing}{PAGE_TOKEN_SEPARATOR}{key}"))
}
...
pub fn decode_page_token(listing: &str, token: &str) -> Option<String> {
    let decoded = String::from_utf8(::hex::decode(token).ok()?).ok()?;
    let (stamped, key) = decoded.split_once(PAGE_TOKEN_SEPARATOR)?;
    (stamped == listing && !key.is_empty()).then(|| key.to_string())
}
```
and the cursor is then used to cut the page of whatever CA the request named — `src/ops/list_certificate_authority_associations.rs:215-222`:
```
        let start = match resume_after.as_deref() {
            None => 0,
            Some(cursor) => ordered
                .iter()
                .position(|association| association.associated_resource_arn.as_str() > cursor)
                .unwrap_or(ordered.len()),
        };
        let page = &ordered[start.min(ordered.len())..];
```
The sibling listing of this crate applies the check this one skips — `src/ops/list_tags.rs:282-291`:
```
/// The opaque `NextToken` for the last tag a page emitted.
///
/// Hex-encoded so the token is opaque to the caller and stays inside `NextToken`'s
/// `len 1..43739` whatever the key contains. The CA's ARN travels with the key so a token
/// cannot resume the listing of a CA other than the one it was issued for.
```
with the decode gate at `src/ops/list_tags.rs:309` (`if token_arn != arn || key.is_empty() {`), pinned by `tests/all/tag_listing.rs:302-331`:
```
/// A continuation token is honoured only for the listing it belongs to: a token this
/// service could not have issued, and one issued for another CA, are both refused rather
/// than answered with a page.
...
        ("a token issued for another CA", issued.clone()),
```
Test coverage for this operation stops at a forged token — `tests/all/private_ca_lifecycle.rs:3720-3732`:
```
    let forged = emulator
        .refused(
            "a forged token",
            "ListCertificateAuthorityAssociations",
            &json!({"CertificateAuthorityArn": arn, "NextToken": "not-a-token"}),
            "InvalidNextTokenException",
        )
```
and the cross-cursor suite crosses LISTINGS, not CAs — `tests/all/private_ca_lifecycle.rs:3742-3743`: "The table crosses every paginated listing of this service with every cursor the others mint over the same state, and with payloads no listing minted at all." So nothing pins a token issued for another CA's associations.

## Steps to Reproduce

1. Create two SERVICE_AFFILIATED certificate authorities A and B (UsageMode=SERVICE_AFFILIATED with ServiceAffiliation), waiting until each reports a settled status
2. On A, call CreateCertificateAuthorityAssociation twice with AssociatedResourceArn values arn:aws:es:us-east-1:<acct>:domain/alpha and .../bravo
3. On B, call CreateCertificateAuthorityAssociation once with AssociatedResourceArn arn:aws:es:us-east-1:<acct>:domain/alpha
4. Call ListCertificateAuthorityAssociations on A with MaxResults=1 and keep the returned NextToken
5. Call ListCertificateAuthorityAssociations on B with that NextToken: the call answers HTTP 200 with B's association dropped (an empty Associations list) instead of InvalidNextTokenException — the same misuse ListTags refuses
