Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: 2b1a983bb85c95cd1415ef2ee329c5da959cc0b5

# State the NextToken-resolution rule once: the same resolve-or-refuse branch is written out verbatim in all three listing handlers

_Filed: 2026-12-06T17:27:25Z_
_Operation: ListHypervisors | Class: maintainability_

> _Note: this issue was identified against the code base at commit `2b1a983bb85c95cd1415ef2ee329c5da959cc0b5`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

All three paginated listings of this crate resolve a client-supplied `NextToken` with the SAME branch, written out three times:

* `match input.next_token.as_deref()` → `None => None`
* `Some(token) => Some(store.resume_after(token, <RESOURCE_TYPE>, &region, <filters>).ok_or_else(|| <Op>ErrorModeled::ValidationException(ValidationException { error_code: None, message: Some(crate::state::PAGE_TOKEN_INVALID_MESSAGE.to_string()) }))?)`

The three copies differ only in three values: the resource-type constant, the filter slice, and the per-operation `ValidationException` variant constructor. Everything that is a RULE — that an absent token means "start at the top", that a token is RESOLVED against the store rather than parsed, that an unresolvable one is the common `ValidationException` with no `ErrorCode` and the one fixed `PAGE_TOKEN_INVALID_MESSAGE` sentence, and that it is never silently treated as page one — is restated in each handler, so the copies can drift: a change to any one of them (the error code, the sentence, the variant, or the decision to refuse rather than restart) silently leaves the other two listings answering an unissued token differently, which is exactly the "one condition, one answer" property the crate states for this class.

The crate already does this the other way twice over:

* the SIBLING page rule of the very same three handlers was hoisted into one place — `crate::state::page_limit`, whose doc says so explicitly — and each handler now carries one line plus a pointer;
* the "refuse with the caller's own error enum" problem is already solved generically in this crate by `crate::state::resolve_resource_arn` and `crate::state::MissingResource::refusal`, both of which take the operation's variant constructor as a closure (`into_modeled: impl FnOnce(ValidationException) -> E`) so the refusal is composed in ONE place for every operation. A `resume_after`-shaped helper that takes `token: Option<&str>`, the resource type, the region, the filters and that same `into_modeled` closure would let each listing keep one call and no restated rule.

No response and no test changes: the resolved boundary, the status, the absent `ErrorCode` and the sentence all stay exactly what they are today.

## Evidence

Copy 1 — `services/service-com-amazonaws-backupgateway-backuponpremises-v20210101/src/ops/list_gateways.rs:164-190`:
```
        let after = match input.next_token.as_deref() {
            None => None,
            Some(token) => Some(
                store
                    // No filters: this listing takes none beside its page controls (the
                    // model gives it `MaxResults` and `NextToken` only), so every token
                    // it issues is a token of the one listing of this region's gateways.
                    .resume_after(token, crate::state::GATEWAY_RESOURCE_TYPE, &region, &[])
                    .ok_or_else(|| {
                        ListGatewaysErrorModeled::ValidationException(ValidationException {
                            error_code: None,
...
                            message: Some(
                                crate::state::PAGE_TOKEN_INVALID_MESSAGE.to_string(),
                            ),
                        })
                    })?,
            ),
        };
```

Copy 2 — `src/ops/list_hypervisors.rs:165-187`:
```
        let after = match input.next_token.as_deref() {
            None => None,
            Some(token) => Some(
                store
                    // No filters, as in `list_gateways`: the model gives this listing
                    // `MaxResults` and `NextToken` only, so a token it issues is a token
                    // of the one listing of this region's hypervisors.
                    .resume_after(token, crate::state::HYPERVISOR_RESOURCE_TYPE, &region, &[])
                    .ok_or_else(|| {
                        ListHypervisorsErrorModeled::ValidationException(ValidationException {
                            error_code: None,
...
                            message: Some(
                                crate::state::PAGE_TOKEN_INVALID_MESSAGE.to_string(),
                            ),
                        })
                    })?,
            ),
        };
```

Copy 3 — `src/ops/list_virtual_machines.rs:175-202`:
```
        let after = match input.next_token.as_deref() {
            None => None,
            Some(token) => Some(
                store
                    .resume_after(
                        token,
                        crate::state::VIRTUAL_MACHINE_RESOURCE_TYPE,
                        &region,
                        &[input.hypervisor_arn.as_deref()],
                    )
                    .ok_or_else(|| {
                        ListVirtualMachinesErrorModeled::ValidationException(ValidationException {
                            error_code: None,
...
                            message: Some(
                                crate::state::PAGE_TOKEN_INVALID_MESSAGE.to_string(),
                            ),
                        })
                    })?,
            ),
        };
```

The crate's own precedent for hoisting the SIBLING page rule out of these same three handlers — `src/state.rs:990-1008`:
```
/// The page size a listing serves for the `MaxResults` a request named:
...
/// Every list operation of this service pages by this one rule, so it is computed here —
/// beside the two bounds it reads — rather than restated by each listing handler: nothing
/// about it is resource-specific, and the paging core ([`Page`]) already relies on it, ...
pub fn page_limit(max_results: Option<i32>) -> usize {
```
and the one line each handler keeps for it: `src/ops/list_gateways.rs:192-193`, `src/ops/list_hypervisors.rs:189-190`, `src/ops/list_virtual_machines.rs:204-205` — all three literally `// The page size is the service's one page rule — see `state::page_limit`.` / `let limit = crate::state::page_limit(input.max_results);`.

The generic idiom this crate already uses to compose ONE refusal for every operation's own error enum — `src/state.rs:3600-3648`:
```
/// How EVERY operation of this service refuses an `arn` that does not identify a resource
/// of one of `kinds` at THIS endpoint, and the kind it names where it does.
///
/// The one place the answer to that condition is composed, as [`MissingResource::refusal`]
/// is the one place a missing resource's is.
...
pub fn resolve_resource_arn<E>(
    arn: &str,
    kinds: &[MintedResource],
    parts: &::http::request::Parts,
    into_modeled: impl FnOnce(ValidationException) -> E,
) -> Result<MintedResource, crate::scaffolded::Scaffolded<E>> {
```

The rule the three copies restate, stated once in the store's own doc — `src/state.rs:1010-1026`:
```
/// The whole `ValidationException$Message` every paginated listing of this service answers
/// a `NextToken` it never issued with.
...
/// Kept here, in one place, because all three listings resolve a token through the one
/// helper and so refuse an unissued one identically.
pub const PAGE_TOKEN_INVALID_MESSAGE: &str = "The pagination token is invalid and cannot be processed.";
```

Existing test coverage that pins the behaviour a hoist must not change: `tests/all/page_token_refusal_wording.rs` (all three listings, sentence asserted by literal text at :44, and the member path and constraint envelope asserted ABSENT at :48-53), `tests/all/page_token_provenance.rs`, `tests/all/page_token_query_identity.rs`, `tests/all/page_token_envelope_spelling.rs`, and `tests/all/page_size_is_one_rule.rs` (the three listings crossed with every `MaxResults` class).

## Steps to Reproduce

1. Open `services/service-com-amazonaws-backupgateway-backuponpremises-v20210101/src/ops/list_gateways.rs:164-190`, `src/ops/list_hypervisors.rs:165-187` and `src/ops/list_virtual_machines.rs:175-202` side by side: the `match input.next_token.as_deref() { None => None, Some(token) => Some(store.resume_after(..).ok_or_else(|| <Op>ErrorModeled::ValidationException(ValidationException { error_code: None, message: Some(crate::state::PAGE_TOKEN_INVALID_MESSAGE.to_string()) }))?) }` branch is identical in all three, differing only in the resource-type constant, the filter slice and the error-enum variant constructor.
2. Note that the SIBLING page rule of the same three handlers is not restated: `src/state.rs:990-1008` holds `page_limit`, and each handler carries a single call plus the comment `// The page size is the service's one page rule — see `state::page_limit`.` (`list_gateways.rs:192`, `list_hypervisors.rs:189`, `list_virtual_machines.rs:204`).
3. Note that the crate already has the idiom needed to do the same for a refusal carried in each operation's own error enum: `src/state.rs:3630-3635` (`resolve_resource_arn`, taking `into_modeled: impl FnOnce(ValidationException) -> E`) and `src/state.rs:3549-3560` (`MissingResource::refusal`, taking the operation's `ResourceNotFoundException` constructor).
4. Read `src/state.rs:1024-1025`: the store's own doc already asserts that "all three listings resolve a token through the one helper and so refuse an unissued one identically" — the sentence describes a single shared resolve-or-refuse path, while three copies of the branch are what actually exists.
5. Conclude the branch should be stated once (a `resume_after`-shaped helper taking the token option, the resource type, the region, the filters and an `into_modeled` closure), leaving every response and the pinning suites `tests/all/page_token_refusal_wording.rs`, `page_token_provenance.rs`, `page_token_query_identity.rs`, `page_token_envelope_spelling.rs` and `page_size_is_one_rule.rs` unchanged.
