Issue-Severity: MEDIUM
Issue-Gap-Class: pagination
Issue-Commit: 0599f24da119d25dd192ce69d814304b9c61b028

# ListResourceSets mints and accepts a BARE page boundary, the one form crate::state says a page token must never be

_Filed: 2026-12-01T15:12:24Z_
_Operation: ListResourceSets | Class: pagination_

> _Note: this issue was identified against the code base at commit `0599f24da119d25dd192ce69d814304b9c61b028`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

Every paginated read of this service stamps its `NextToken` with the collection the boundary belongs to — either by carrying the collection name beside the key (`encode_policy_page_token`, `encode_account_page_token`, `encode_scoped_page_token`, `encode_namespaced_list_page_token`, `encode_discovered_resources_page_token`, `encode_shield_attack_page_token`) or because the store key itself begins with the collection's prefix (`third_party_firewall_policy_key_prefix`). `ListResourceSets` is the single exception: it mints `encode_key_token(id)` over the resource set's BARE `Base62Id`, and it accepts any token whose decoded value merely LOOKS like a `Base62Id`.

That is exactly the use `encode_key_token`'s own documentation reserves for operations "whose key already carries the collection it belongs to" — a bare `Base62Id` carries nothing of the sort — and it is the form the crate's own page-token rule says must be refused rather than resumed from. The consequence is the one that rule names: a token that is a well-formed hex encoding of any 22-character alphanumeric string (one this service never minted, e.g. a forged or stale-from-another-engine boundary) is taken as the lower bound of `store.resource_sets.range(lower..)`, so every resource set sorting below it is silently dropped and the remainder — or an empty list — is reported as a complete page with no `NextToken`. Every sibling listing answers such a token with a 400 instead.

## Evidence

The helper's own contract, `services/service-com-amazonaws-fms-awsfms-20180101/src/state.rs:3776-3785`:
```
/// Encode an arbitrary page boundary (the store key the next page starts at) as
/// an opaque `PaginationToken`, for the paginated operations whose key already
/// carries the collection it belongs to.
...
pub fn encode_key_token(key: &str) -> String {
    ::hex::encode(key)
}
```

The key `ListResourceSets` passes it is a bare id — `state.rs:1424-1427`: "Stored resource sets, keyed by the `Base62Id` this service minted." — `services/service-com-amazonaws-fms-awsfms-20180101/src/ops/list_resource_sets.rs:231-233`:
```
        let next_token = remaining
            .next()
            .map(|(id, _)| crate::state::encode_key_token(id));
```

The accepting side, `list_resource_sets.rs:194-195`, is `crate::state::decode_base62_page_token(token)`, which adds only a SHAPE check and no collection check — `state.rs:3847-3852`:
```
pub fn decode_base62_page_token(token: &str) -> Option<String> {
    let decoded = decode_key_token(token)?;
    let is_base62_id = decoded.chars().count() == 22
        && decoded.chars().all(|c| c.is_ascii_alphanumeric());
    is_base62_id.then_some(decoded)
}
```

The siblings that DO stamp, in the same crate: `ops/list_policies.rs:243-245` (`encode_policy_page_token(policy_id)`), `ops/list_resource_set_resources.rs:271-273` (`encode_scoped_page_token(&set_id, uri)`), `ops/list_member_accounts.rs:221-226` (`encode_account_page_token(MEMBER_ACCOUNTS_PAGE, account_id)`), `ops/list_apps_lists.rs:209-215` and `ops/list_protocols_lists.rs:205-211` (`namespaced_list_page`, i.e. `encode_namespaced_list_page_token`), `ops/get_protection_status.rs:368-376`, `ops/list_discovered_resources.rs:327-334`.

The rule the crate states for ALL of them, `services/service-com-amazonaws-fms-awsfms-20180101/tests/all/collection_scoped_page_tokens.rs:6-14`:
```
//! The rule: a paginated read resumes from a `NextToken` only when the boundary
//! the token decodes to is a key of the collection THAT read pages — which takes
//! both the collection the boundary belongs to (the stamp the token carries, or
//! the prefix the collection's composite keys carry) and that collection's own
//! key form. A boundary of another collection, or a bare key carrying no
//! collection at all, names no page here however well its shape fits, so the
//! request is refused as a bad request rather than resumed from: resuming would
//! silently drop every item sorting below the foreign boundary and report the
//! remainder — or nothing at all — as a complete page.
```
`ListResourceSets` is NOT one of the six rows that suite ranges over (`collection_scoped_page_tokens.rs:176-228` lists `ListPolicies`, `ListAppsLists`, `ListProtocolsLists`, `ListMemberAccounts`, `ListComplianceStatus`, `GetProtectionStatus`), and the suite that does cover its tokens only offers values that fail the SHAPE check — `tests/all/resource_set_listing.rs:437-442` forges `state::encode_key_token("tooshort")`, a 36-character id, and `"z".repeat(23)` — never a 22-character alphanumeric one, so the gap is untested.

## Steps to Reproduce

1. POST AssociateAdminAccount {"AdminAccount": "<emulator account>"} to open the administrator gate.
2. POST PutResourceSet three times to create three resource sets; note the minted 22-character `Id` values and sort them ascending.
3. Hand-build a NextToken that this service never minted: hex-encode a 22-character alphanumeric string that sorts ABOVE the first stored id (e.g. hex of "zzzzzzzzzzzzzzzzzzzzzz").
4. POST ListResourceSets {"NextToken": "<that hex>"}. Observed: HTTP 200 with an empty/truncated `ResourceSets` array and no `NextToken` — the forged bare boundary was used as the range lower bound. Expected (the crate's own rule): HTTP 400 `InvalidInputException`, as `ListPolicies`, `ListMemberAccounts`, `ListComplianceStatus` and the rest answer for a bare key.
5. For contrast, POST ListPolicies {"NextToken": "<hex of a bare 36-char PolicyId-shaped key>"}: HTTP 400 — the stamped collection check refuses it.
