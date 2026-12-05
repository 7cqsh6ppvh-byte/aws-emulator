Issue-Severity: MEDIUM
Issue-Gap-Class: validation
Issue-Commit: d671018ed1c515df7e9bda9058cd6c2b6fc6d183

# The search nextToken carries its cursor and its expiry unauthenticated, so a caller can rewrite both and resume a position/lifetime the service never issued

_Filed: 2026-11-30T10:54:52Z_
_Operation: SearchDiscoverableRegistryRecords | Class: validation_

> _Note: this issue was identified against the code base at commit `d671018ed1c515df7e9bda9058cd6c2b6fc6d183`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`SearchDiscoverableRegistryRecords`'s `nextToken` is a plain hex encoding of `v1:<expires_at>:<served>:<sha256 fingerprint>` — every field of it is request-derived and nothing authenticates it. `resume_at` reads the position (`served`) and the expiry instant (`expires_at`) straight back out of the string the CALLER sent and checks only (a) that the string parses, (b) that the fingerprint equals the SHA-256 digest of the search the resuming request itself describes, and (c) that `expires_at` lies in `(now, now + 15min]`.

Consequences, both reachable with no secret knowledge — hex-decode any token the service handed back for the search, edit the two decimal fields, hex-encode again (the fingerprint is left untouched, and the resuming request repeats the same search anyway, so it still matches):

1. The documented lifetime is unenforceable. The model says "A pagination token expires 15 minutes after the service returns the first page", and the handler models that refusal (`TokenRefusal::Expired`). But the service holds nothing about when the first page was returned — the instant travels inside the caller's own string — so rewriting `expires_at` to `now + 600` makes a token minted hours or days ago resume the search again, indefinitely. The crate already noticed one tampering vector and bounded it (an expiry further out than one whole lifetime is read as expired), and the test comment claims "the rule cannot be stretched by a token carrying a later instant" — but stretching it needs no *later* instant, only a nearer one, which the same code accepts.

2. The cursor is the caller's to choose. `served` is read from the token and fed to `.skip(page.served)`, so a caller can name any offset in the ranking — re-serving records it already has, or skipping past records the search never offered it. The crate's own tests demonstrate exactly this: they mint `Page { served: 5, expires_at: issued }` with the public codec for a search whose pages were never walked to offset 5, and the "within its lifetime" row is answered 200.

The gap is also untested: the only "a token this service did not issue" rows are `"not-a-token"`, `"bulk00000001"` and `"ffff"`, all refused by the hex/`v1:` parse alone; no row carries a value the caller re-encoded in the minted shape.

Secondary symptom of the same scheme: the fingerprint digests the `registryIds` strings VERBATIM, while every other decision in this crate normalises a `RegistryIdentifier` through `crate::state::registry_id_from_identifier` — including the sibling list read's token, whose comment says the token's registry is "read out of the `RegistryIdentifier` the same way the resource the decision below is taken against is". So a list walk resumes whichever of the two admitted forms each page names, while a search walk that names the registry by id on page 1 and by its ARN on page 2 is refused 400, though both forms name one registry.

The crate already depends on `service-common`, whose `page_tokens` module exists for precisely this distinction.

## Evidence

Model rule — smithy_query(query="doc", shape="SearchDiscoverableRegistryRecordsRequest", member="nextToken"):
"The pagination token from a previous response. Use it to retrieve the next page of results, and send the same searchQuery, registryIds, filters, and searchType that you used for the first page. If any of them differ, the request fails with a ValidationException. A pagination token expires 15 minutes after the service returns the first page."

The token is plain hex of caller-readable fields — services/service-com-amazonaws-agentregistry-agentregistry/src/state/search_page.rs:150-156:
```
pub fn token(page: &Page, served: usize, of: &SearchFingerprint) -> String {
    hex::encode(format!(
        "{TOKEN_PREFIX}{}:{served}:{}",
        page.expires_at,
        of.as_str()
    ))
}
```
and the fingerprint it carries is an UNKEYED digest of request text — search_page.rs:61: `Self(hex::encode(Sha256::digest(canonical.as_bytes())))`.

The resume path trusts both caller-supplied numbers — search_page.rs:123-142:
```
    let mut parts = payload.split(':');
    let (Some(expires_at), Some(served), Some(fingerprint), None) = ...
    let (Ok(expires_at), Ok(served)) = (expires_at.parse::<u64>(), served.parse::<usize>()) else {
        return Err(TokenRefusal::NotIssued);
    };
    if fingerprint != of.as_str() { return Err(TokenRefusal::OtherSearch); }
    if now >= expires_at || expires_at > now.saturating_add(TOKEN_LIFETIME.as_secs()) {
        return Err(TokenRefusal::Expired);
    }
    Ok(Page { served, expires_at })
```
with the module doc that states the design — search_page.rs:13-18: "NOTHING IS STORED. A search is a read, so it may not change what a later caller sees: the token itself carries the position it resumes at, the instant this search's pages stop being resumable, and a DIGEST of the search it belongs to."

The handler consumes the caller's cursor directly — src/ops/search_discoverable_registry_records.rs:230-233 and :288-296:
```
            Some(token) => search_page::resume(token, &fingerprint).map_err(refused_token)?,
...
        let registry_records: Vec<RegistryRecordSummary> = ranked.into_iter().skip(page.served).take(max_results)...
        let next_token = (search_type.pages_beyond_the_first() && served < matched)
            .then(|| search_page::token(&page, served, &fingerprint));
```
and words the refusal for a condition it cannot actually detect — search_discoverable_registry_records.rs:795-802: `TokenRefusal::Expired => field_validation("nextToken", &format!("the pagination token expired: a token expires {} minutes after the first page is returned.", ...))`.

The claim the code does not keep, and the proof a caller-chosen cursor is honoured — tests/all/discovery_read_path.rs:2304-2306 and :2326-2348:
"// The lifetime bounds the token from both sides: an expiry further out than one whole
// lifetime is one no first page of this search can have issued, so it names no page
// either — the rule cannot be stretched by a token carrying a later instant."
```
    let expired = search_page::token(&Page { served: 5, expires_at: issued }, 5, &fingerprint);
...
    for (case, token, expected) in [
        ("a token within its lifetime", token, 200),
        ("a token past its lifetime", expired, 400),
```
(the 200 row is a hand-minted `served: 5` cursor for a search whose pages were never walked).

The only "not issued" coverage — tests/all/discovery_read_path.rs:2245-2251: "// A string this service never issued names no position at all..." `for refused in ["not-a-token", "bulk00000001", "ffff"]` — all three fail the hex/prefix parse, so the re-encoded case is neither implemented nor tested.

Secondary symptom, both sides in this crate: search_page.rs:51-56 digests the raw strings —
```
        let _ = write!(canonical, "n{};", registry_ids.len());
        for registry_id in registry_ids { field(&mut canonical, "r", registry_id); }
```
while the sibling list read normalises — src/ops/list_discoverable_registry_records.rs:207-217 ("the token's own payload names a registry, and the request names one too — read out of the `RegistryIdentifier` the same way the resource the decision below is taken against is ([`crate::state::registry_id_from_identifier`])") and :277 `.map(|last| encode_next_token(&registry.registry_id, last));`.

The facility already in the dependency graph — services/common/src/page_tokens.rs:3-17: "The ONE way a service tells a continuation token it ISSUED from one a caller built. ... a read that only checks the token's SHAPE honours any value of that shape, and a caller can name a position the service never offered ... So a token carries an AUTHENTICATOR over its own cursor, computed under a secret the issuing store draws from the system's randomness and never reveals".

## Steps to Reproduce

1. Build the seeded router of tests/all/discovery_read_path.rs (`seeded_router()`), which holds the bulk registry used by `a_search_token_resumes_only_the_search_it_was_issued_for`.
2. POST /discoverable-records-search with {"searchQuery": "bulk", "registryIds": ["<BULK_REGISTRY>"], "searchType": "KEYWORD", "maxResults": 5} and keep the returned nextToken T.
3. Hex-decode T yourself: the payload reads `v1:<expires_at>:5:<64 hex chars>` — no secret, no authenticator.
4. Rewrite the `served` field from 5 to 0 (or 1, or 10_000), hex-encode the payload again, and replay the SAME body with that nextToken: answered 200 with a page starting at an offset the service never offered (records the caller already holds, or past the ranking).
5. Take the same token an hour later (or build one from an older recorded response), rewrite `expires_at` to `now + 600`, hex-encode and replay: answered 200, although the model says "A pagination token expires 15 minutes after the service returns the first page" and the handler models the `TokenRefusal::Expired` refusal for exactly that case.
6. Contrast with the sibling read: run page 1 of ListDiscoverableRegistryRecords naming the registry by its bare id and replay the token with the registry's full ARN — it resumes (list_discoverable_registry_records.rs:216-217 normalises). Run page 1 of the search naming the registry by id and replay the token with the same registry's ARN — answered 400 "the request must repeat the searchQuery, registryIds, filters and searchType ...".
