Issue-Severity: LOW
Issue-Gap-Class: pagination
Issue-Commit: a5982d008fc6c4dcbaca7319c24cc7fc5a575614

# resume_after honours an upper/mixed-case hex NextToken that encode_page_token can never mint

_Filed: 2026-12-03T13:14:06Z_
_Operation: ListHypervisors | Class: pagination_

> _Note: this issue was identified against the code base at commit `a5982d008fc6c4dcbaca7319c24cc7fc5a575614`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

Every paginated listing of this crate (ListGateways, ListHypervisors, ListVirtualMachines) resolves its `NextToken` through `ComAmazonawsBackupgatewayBackuponpremisesV20210101State::resume_after`, whose contract is that only a token THIS STORE REALLY ISSUED resumes a listing and that every other string is refused with `PAGE_TOKEN_INVALID_MESSAGE`.

The token is minted by `encode_page_token`, which is `hex::encode(...)` — it emits LOWERCASE hex digits and nothing else, so an upper- or mixed-case spelling is a string this store can never have handed out. But `decode_page_token` resolves the token with `hex::decode`, which accepts `0-9`, `a-f` AND `A-F`: an upper-cased copy of an issued token decodes to the very same payload, passes the boundary/filters comparison and the `is_minted_resource_arn` provenance check, and is served as a page. So a `NextToken` this service never issued is accepted, contradicting `resume_after`'s own documented rule, and the leniency sits one layer away from the sibling rule the crate states for the boundary INSIDE the token, where an upper-case spelling of a minted id is explicitly not an id this store minted (and is pinned refused by `tests/all/page_token_provenance.rs`).

The same helper serves all three listings, so the gap is one rule in one place; `ListHypervisors` is cited because its handler calls `resume_after` directly at `src/ops/list_hypervisors.rs:168-172`. The fix is to make the decode as strict about the token's spelling as the crate already is about the boundary's — e.g. resolve only a token equal to the `encode_page_token` rendering of the payload it decodes to — which leaves every token this service issues (always lowercase) resolving exactly as today.

## Evidence

The one place a token is minted — lowercase hex only — `services/service-com-amazonaws-backupgateway-backuponpremises-v20210101/src/state.rs:3216-3218`:
```
pub fn encode_page_token(arn: &str, filters: &[Option<&str>]) -> String {
    hex::encode(page_token_payload(arn, filters))
}
```
(the `hex` crate is the codec: `Cargo.toml:24-26` — "Codec for the opaque `ListGateways` pagination token (hex of the page boundary)" / `hex = { workspace = true }`).

The decode, which accepts any case — `src/state.rs:3265-3274`:
```
fn decode_page_token(
    token: &str,
    resource_type: &str,
    filters: &[Option<&str>],
) -> Option<String> {
    let decoded = String::from_utf8(hex::decode(token).ok()?).ok()?;
    let boundary = decoded.split(PAGE_TOKEN_FIELD_SEPARATOR).next()?;
    (decoded == page_token_payload(boundary, filters) && is_resource_arn(boundary, resource_type))
        .then(|| boundary.to_string())
}
```

The rule the code breaks — `src/state.rs:2814-2824` (`resume_after`'s doc):
```
    /// `Some` only for a token THIS STORE REALLY ISSUED for THIS listing, which is a
    /// question about the store and not about the spelling of the token: the boundary a
    /// token encodes is a key a page of this listing ended on, so it has to be an ARN this
    /// store MINTED for that resource type IN THAT REGION
    /// ([`Self::is_minted_resource_arn`]) and one of the region this listing reports
    /// ([`arn_is_in_region`]). Everything else is `None` —
    /// not hex, not UTF-8, not an ARN of this service, an ARN naming another resource
    /// type, an ARN of another region's listing, and an ARN of the right shape that this
    /// store never minted — and the caller answers `None` with the modelled
    /// `ValidationException`, never by silently restarting the listing from the top
```
and the caller that acts on it — `src/ops/list_hypervisors.rs:165-186`:
```
        let after = match input.next_token.as_deref() {
            None => None,
            Some(token) => Some(
                store
                    .resume_after(token, crate::state::HYPERVISOR_RESOURCE_TYPE, &region, &[])
                    .ok_or_else(|| {
                        ListHypervisorsErrorModeled::ValidationException(ValidationException {
```

The sibling rule in the SAME module, which is strict about exactly this spelling — `src/state.rs:3315-3324`:
```
/// The sequence a minted resource id encodes, or `None` for an id this store would not
/// have minted under `prefix`.
///
/// The inverse of [`minted_resource_id`], and strict about the spelling: the id has to be
/// EXACTLY what this store renders for that sequence, so an unpadded, over-padded or
/// upper-case spelling of the same number is not an id this store minted.
```

Test coverage: the token-provenance rows span the spelling of the boundary but never the case of the HEX envelope — `tests/all/page_token_provenance.rs:326-345`:
```
        (
            "a minted sequence spelled unpadded".to_string(),
...
            "a minted sequence with an extra padding digit".to_string(),
```
and the refusal rows of `tests/all/gateway_lifecycle.rs:1000-1008` are "not hex at all", "odd-length hex", "hex of something that is not a gateway ARN", "hex of an ARN from another service" — no row presents an issued token re-spelled in upper case, so nothing pins today's acceptance.

## Steps to Reproduce

1. Import two hypervisors in one region so `ListHypervisors` has to page (`ImportHypervisorConfiguration` twice).
2. Call `ListHypervisors` with `{"MaxResults": 1}` and keep the `NextToken` it returns — `src/state.rs:3216-3218` shows it is `hex::encode(...)`, so every digit is lowercase.
3. Upper-case the token string (`a-f` -> `A-F`) and call `ListHypervisors` again with it.
4. Observe HTTP 200 and page two: `hex::decode` at `src/state.rs:3270` accepts the upper-case digits, the payload comparison and `is_minted_resource_arn` then pass, so `resume_after` answers `Some`.
5. Compare with `src/state.rs:2814-2824`, which states `Some` is answered "only for a token THIS STORE REALLY ISSUED" and that "[e]verything else is `None`" with the modelled `ValidationException` — the upper-cased string is one `encode_page_token` can never mint.
6. Compare with `src/state.rs:3318-3324`, where the crate refuses "an unpadded, over-padded or upper-case spelling" of a minted id, and with `tests/all/page_token_provenance.rs:326-345`, which pins those refusals — the hex envelope is the one layer where the spelling is not checked.
