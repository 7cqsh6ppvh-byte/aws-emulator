Issue-Severity: MEDIUM
Issue-Gap-Class: pagination
Issue-Commit: 106578032ca36eb42cecd376837306e21cce8a8f

# ListCertificateAuthorityAssociations accepts a NextToken it never issued instead of refusing it

_Filed: 2026-12-04T20:16:30Z_
_Operation: ListCertificateAuthorityAssociations | Class: pagination_

> _Note: this issue was identified against the code base at commit `106578032ca36eb42cecd376837306e21cce8a8f`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

Like the replica listing, this handler rolls its own `NextToken` codec that is a bare hex encoding of the resume key, with no listing stamp, while the crate already owns the stamped codec `crate::state::encode_page_token` / `decode_page_token` that the sibling `ListCertificateAuthorities` handler calls precisely so that "a token one listing issued cannot resume another". `decode_next_token` here accepts anything that is valid hex decoding to non-empty UTF-8, so a token minted by any other listing of this service — or arbitrary caller-invented hex — is taken as an association cursor and the page is cut on it.

The cut is then `association.associated_resource_arn.as_str() > cursor`, so what the caller gets back depends on how the foreign payload happens to sort against the associated resource ARNs: the cursor `"another-listing\u{1f}arn:aws:acm-pca:..."` that the crate's own test uses as the canonical foreign token sorts before every `arn:...` association, so the handler answers the FIRST page again; a cursor such as a replica listing's `"us-west-2"` sorts after every `arn:...` association, so the handler answers an EMPTY page with no NextToken and the caller concludes the listing is finished and loses the whole tail. Either way the service silently serves a page for a token it did not issue, which is exactly what the sibling handler's comment says must never happen.

## Evidence

The rule and the helper the sibling uses — services/service-com-amazonaws-acmpca-acmprivateca/src/ops/list_certificate_authorities.rs:172-182:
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
```
src/state.rs:566-580:
```
/// ... and stamped with the listing so a token one listing issued cannot resume
/// another.
pub fn encode_page_token(listing: &str, key: &str) -> String { ... }
pub fn decode_page_token(listing: &str, token: &str) -> Option<String> {
    let decoded = String::from_utf8(::hex::decode(token).ok()?).ok()?;
    let (stamped, key) = decoded.split_once(PAGE_TOKEN_SEPARATOR)?;
    (stamped == listing && !key.is_empty()).then(|| key.to_string())
}
```
The handler that skips it — src/ops/list_certificate_authority_associations.rs:263-291:
```
fn encode_next_token(associated_resource_arn: &str) -> String {
    ::hex::encode(associated_resource_arn)
}
...
fn decode_next_token(token: &str) -> Result<String, ListCertificateAuthorityAssociationsError> {
    ...
    let bytes = ::hex::decode(token).map_err(|_| invalid())?;
    let resource_arn = String::from_utf8(bytes).map_err(|_| invalid())?;
    if resource_arn.is_empty() {
        return Err(invalid().into());
    }
    Ok(resource_arn)
}
```
and the cut it feeds — src/ops/list_certificate_authority_associations.rs:206-213:
```
        let start = match resume_after.as_deref() {
            None => 0,
            Some(cursor) => ordered
                .iter()
                .position(|association| association.associated_resource_arn.as_str() > cursor)
                .unwrap_or(ordered.len()),
        };
```
Contrast the two siblings that DO guard: ListTags refuses a token not minted for this CA — src/ops/list_tags.rs:309-311 `if token_arn != arn || key.is_empty() { return Err(invalid().into()); }` — and ListPermissions refuses a payload whose second field is not an account id — src/ops/list_permissions.rs:311-316. tests/all/refusal_message_text.rs:418-420 states its scope as "Every paginated listing of this service, crossed with the ways a `NextToken` fails to be one of its cursors", yet refusal_message_text.rs:441 declares `let listings: [(&str, Value); 3] = [` and omits this operation, so the row refusal_message_text.rs:466 `("a cursor of another listing", encode_page_token("another-listing", &arn)),` is never run against it.

## Steps to Reproduce

1. Create a CA with UsageMode=SERVICE_AFFILIATED and a ServiceAffiliation, wait for it to settle, then associate two resources with CreateCertificateAuthorityAssociation.
2. Call ListCertificateAuthorityAssociations with MaxResults=1 to confirm the listing truncates and issues a NextToken.
3. Call ListCertificateAuthorityAssociations with a NextToken this listing never minted but which is well-formed hex of non-empty text — e.g. `encode_page_token("another-listing", ca_arn)` (the crate's own canonical foreign token), or a ListCertificateAuthorityReplicas token such as hex("us-west-2").
4. Observe HTTP 200 — the first page repeated for the first token, an empty page with no NextToken for the second — instead of the InvalidNextTokenException that ListCertificateAuthorities, ListTags and ListPermissions answer for the same token.
