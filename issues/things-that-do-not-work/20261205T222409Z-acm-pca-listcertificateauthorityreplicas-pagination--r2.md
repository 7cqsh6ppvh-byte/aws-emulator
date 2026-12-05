Issue-Severity: MEDIUM
Issue-Gap-Class: pagination
Issue-Commit: e89ba01db85cb4ae004e69a1cec20db2bcf3fb79

# ListCertificateAuthorityReplicas NextToken is not bound to the CA it was issued for, so another CA's cursor silently cuts the listing

_Filed: 2026-12-05T22:24:09Z_
_Operation: ListCertificateAuthorityReplicas | Class: pagination_

> _Note: this issue was identified against the code base at commit `e89ba01db85cb4ae004e69a1cec20db2bcf3fb79`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

The continuation token this listing mints carries only the LISTING name and the Region the page stopped at; the primary certificate authority whose replicas were being paged is not part of the token and is not checked on decode. A token minted while paging CA A's replicas is therefore accepted when it is handed to `ListCertificateAuthorityReplicas` for CA B: `decode_page_token` only compares the stamped listing name, so the handler resumes B's replicas strictly after A's Region cursor and silently drops every replica of B whose Region sorts at or below it, answering HTTP 200 with a short or empty `Replicas` list instead of the `InvalidNextTokenException` the operation models.

The sibling per-CA listing in this same crate, `ListTags`, puts the CA's ARN inside its token for exactly this reason and refuses a token issued for another CA, pinned by a test. The shared helper's doc states only the weaker guarantee it implements ("a token one listing issued cannot resume another"), which is enough for the account-wide `ListCertificateAuthorities` but not for a listing whose items belong to one CA.

## Evidence

The decode checks nothing but the listing name — `services/service-com-amazonaws-acmpca-acmprivateca/src/ops/list_certificate_authority_replicas.rs:177-190`:
```
        // A cursor is one of THIS listing's own tokens or it is not a cursor at all: a
        // token this service did not issue for this listing — another listing's cursor
        // among them — is refused, never read as "start again from the beginning", which
        // would silently serve the first page to a caller that asked to resume.
        let resume_after = match input.next_token.as_deref() {
            Some(token) => Some(
                crate::state::decode_page_token(
                    crate::state::LISTING_CERTIFICATE_AUTHORITY_REPLICAS,
                    token,
                )
                .ok_or_else(invalid_next_token)?,
            ),
            None => None,
        };
```
The shared helper stamps the listing and nothing else — `src/state.rs:578-589`:
```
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
and the cursor cuts the page of whatever CA the request named — `src/ops/list_certificate_authority_replicas.rs:226-233`:
```
        let start = match resume_after.as_deref() {
            None => 0,
            Some(cursor) => ordered
                .iter()
                .position(|replica| replica.region.as_deref().unwrap_or_default() > cursor)
                .unwrap_or(ordered.len()),
        };
        let page = &ordered[start.min(ordered.len())..];
```
The sibling listing of this crate binds its token to the CA — `src/ops/list_tags.rs:285-289`:
```
/// Hex-encoded so the token is opaque to the caller and stays inside `NextToken`'s
/// `len 1..43739` whatever the key contains. The CA's ARN travels with the key so a token
/// cannot resume the listing of a CA other than the one it was issued for.
```
with the gate at `src/ops/list_tags.rs:309` (`if token_arn != arn || key.is_empty() {`) and the test at `tests/all/tag_listing.rs:330` (`("a token issued for another CA", issued.clone()),`).
Test coverage for this operation stops at a forged token — `tests/all/private_ca_lifecycle.rs:3132-3141`:
```
    // A token this listing never minted is refused rather than silently answering the whole
    // set.
    let forged = emulator
        .refused(
            "a forged token",
            "ListCertificateAuthorityReplicas",
            &json!({"CertificateAuthorityArn": primary_arn, "NextToken": "not-a-token"}),
            "InvalidNextTokenException",
        )
```
and the cross-cursor suite crosses LISTINGS rather than CAs — `tests/all/private_ca_lifecycle.rs:3742-3743`.

## Steps to Reproduce

1. Create and activate two primary certificate authorities A and B (create, GetCertificateAuthorityCsr, IssueCertificate under template/RootCACertificate/V1, ImportCertificateAuthorityCertificate) so both are ACTIVE
2. On A, call BatchCreateCertificateAuthorityReplica with ReplicaRegion entries us-west-2 and ap-southeast-1
3. On B, call CreateCertificateAuthorityReplica with ReplicaRegion ap-southeast-1
4. Call ListCertificateAuthorityReplicas on A with MaxResults=1 and keep the returned NextToken (its cursor key is the Region ap-southeast-1)
5. Call ListCertificateAuthorityReplicas on B with that NextToken: the call answers HTTP 200 with B's ap-southeast-1 replica dropped instead of InvalidNextTokenException — the same misuse ListTags refuses
