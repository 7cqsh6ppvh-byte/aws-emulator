Issue-Severity: MEDIUM
Issue-Gap-Class: pagination
Issue-Commit: f8d9d7b611fe9c9dbb200b0083e2dfdf2461d402

# ListPermissions NextToken is not bound to the CA it was issued for, so another CA's token silently cuts the listing

_Filed: 2026-12-05T09:08:24Z_
_Operation: ListPermissions | Class: pagination_

> _Note: this issue was identified against the code base at commit `f8d9d7b611fe9c9dbb200b0083e2dfdf2461d402`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

The ListPermissions continuation token carries only the (principal, source account) pair of the last grant a page emitted; the certificate authority the listing was paging is not part of it and is not checked on decode. A token issued for CA A is therefore accepted when it is handed to ListPermissions for CA B, and the handler resumes B's grants strictly after that pair — silently dropping every grant of B that sorts at or below it (for the usual single grant to `acm.amazonaws.com` that means an empty page) and answering HTTP 200 instead of `InvalidNextTokenException`. The sibling per-CA listing in this same crate, `ListTags`, carries the CA ARN inside its token for exactly this reason and refuses a token issued for another CA, and that refusal is pinned by a test; `ListPermissions` skips the same check even though its own token test only covers malformed payloads.

## Evidence

The token and its decode carry no CA — `src/ops/list_permissions.rs:284-291` and `:306-316`:
```
/// The opaque `NextToken` for the last grant a page emitted.
...
fn encode_next_token(permission: &crate::state::PermissionRecord) -> String {
    let (principal, source_account) = permission.key();
    ::hex::encode(format!("{principal}{CURSOR_SEPARATOR}{source_account}"))
}
...
    let (principal, source_account) = decoded.split_once(CURSOR_SEPARATOR).ok_or_else(invalid)?;
    if principal.is_empty()
        || source_account.len() != 12
        || !source_account.chars().all(|digit| digit.is_ascii_digit())
    {
        return Err(invalid().into());
    }
```
and it is used to cut the page of whatever CA the request named — `src/ops/list_permissions.rs:228-235`:
```
        let start = match resume_after.as_ref() {
            None => 0,
            Some(cursor) => ordered
                .iter()
                .position(|permission| permission.key() > (cursor.0.as_str(), cursor.1.as_str()))
                .unwrap_or(ordered.len()),
        };
```
The sibling listing applies the check this one skips — `src/ops/list_tags.rs:285-287`:
```
/// ... The CA's ARN travels with the key so a token
/// cannot resume the listing of a CA other than the one it was issued for.
```
with the decode gate at `src/ops/list_tags.rs:309` (`if token_arn != arn || key.is_empty()`), pinned by `tests/all/tag_listing.rs:302-341`:
```
/// A continuation token is honoured only for the listing it belongs to: a token this
/// service could not have issued, and one issued for another CA, are both refused rather
/// than answered with a page.
...
        ("a token issued for another CA", issued.clone()),
```
ListPermissions' own token test (`tests/all/permissions.rs:467-504`) exercises only "not hex", "no separator", a non-12-digit account, an empty principal and non-UTF-8 — never a token issued for another CA.

## Steps to Reproduce

1. Create two certificate authorities, A and B.
2. On A, call CreatePermission for principal acm.amazonaws.com with all three actions, twice more with distinct SourceAccount values so A's listing is truncatable.
3. On B, call CreatePermission for principal acm.amazonaws.com (one grant).
4. Call ListPermissions on A with MaxResults=1 and keep the returned NextToken.
5. Call ListPermissions on B with that NextToken: the call answers HTTP 200 with a page that skips B's grant instead of InvalidNextTokenException — the same misuse ListTags refuses.
