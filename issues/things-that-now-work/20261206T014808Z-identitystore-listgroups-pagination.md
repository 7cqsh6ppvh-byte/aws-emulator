Issue-Severity: MEDIUM
Issue-Gap-Class: pagination
Issue-Commit: ee38a53360f0aed24d6eb83949a7c1071881a2f6

# An upper/mixed-case hex NextToken that encode_cursor can never mint is honoured as a cursor instead of refused

_Filed: 2026-12-06T01:48:08Z_
_Operation: ListGroups | Class: pagination_

> _Note: this issue was identified against the code base at commit `ee38a53360f0aed24d6eb83949a7c1071881a2f6`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

Every listing of this service resumes through the one shared cursor codec in `crate::state`: `encode_cursor` writes the resource id as hex and `decode_cursor` reads it back. `::hex::encode` emits only the lower-case digits `0-9a-f`, so the ONLY token this service can ever mint is lower-case hex. `::hex::decode`, however, accepts upper-case and mixed-case hex equally, so `decode_cursor("<TOKEN>".to_ascii_uppercase())` returns the same resource id as the minted token and `page_of` resumes the walk at that record.

That makes the service honour a `NextToken` it did not mint, which is exactly what the codec's own doc and the shared paged walk say must be refused, and what the ListGroups suite's own test is named for. The same acceptance holds for all five listings that go through `page_of` (ListGroups, ListUsers, ListGroupMemberships, ListGroupMembershipsForMember, ListIdentityStores), because the codec is shared.

The gap is in the accept/refuse decision only: the uppercase form names the same record, so the page contents are right — what is wrong is that a token outside the set `encode_cursor` can produce is treated as one of this service's own cursors, against the rule the crate states for it.

## Evidence

The minting half emits lower case only and documents the token as travelling back unchanged — services/service-com-amazonaws-identitystore-awsidentitystore/src/state.rs:1850-1858:

    /// The cursor for a page that starts at the resource `resource_id` names.
    ///
    /// Hex of the id rather than the id itself, so a caller cannot read structure into the
    /// token and has nothing to build one from: a `NextToken` is opaque and only ever
    /// travels back unchanged. Hex also satisfies the modelled `NextToken` pattern
    /// `^[-a-zA-Z0-9+=/:_]*$`.
    pub fn encode_cursor(resource_id: &str) -> String {
        ::hex::encode(resource_id.as_bytes())
    }

The reading half claims to answer `None` for a token this service did not mint, but delegates the decision to `::hex::decode` — services/service-com-amazonaws-identitystore-awsidentitystore/src/state.rs:1860-1864:

    /// The resource id a cursor minted by [`encode_cursor`] carries, or `None` when the
    /// token was not minted by this service.
    pub fn decode_cursor(token: &str) -> Option<String> {
        String::from_utf8(::hex::decode(token).ok()?).ok()
    }

The shared paged walk states the rule the two halves are supposed to implement — services/service-com-amazonaws-identitystore-awsidentitystore/src/state/pagination.rs:62-74:

        // A `NextToken` is this service's own opaque cursor: it names the record the next page
        // starts at. One this service did not mint, or one naming a record this listing does
        // not reach, is refused rather than silently restarting the walk.
        let start = match next_token {
            None => 0,
            Some(token) => decode_cursor(token)
                .and_then(|resource_id| {
                    records
                        .iter()
                        .position(|record| id_of(record) == resource_id)
                })
                .ok_or_else(|| validation(unresumable_token_message))?,
        };

The crate is pinned to `hex` 0.4.3 — Cargo.lock:5787-5789:

    [[package]]
    name = "hex"
    version = "0.4.3"

whose `decode` is documented as case-insensitive ("Both, upper and lower case characters are valid in the input string and can even be mixed"), while `encode` produces lower case only — so lower-case hex is the whole set `encode_cursor` can mint and `decode_cursor` accepts strictly more than that.

Test coverage: the ListGroups suite owns this rule and does not reach the case — services/service-com-amazonaws-identitystore-awsidentitystore/tests/all/list_groups.rs:536-575:

    async fn a_next_token_this_service_did_not_issue_is_refused() {
    ...
        let token = string(&first, "NextToken", case);
    ...
        let stranger = "0123abcd-4567-89ab-cdef-0123456789ab";
        for bad in [
            "not-a-cursor".to_string(),
            hex::encode(b"00000000-0000-4000-8000-000000000000"),
            hex::encode(stranger.as_bytes()),
            hex::encode(stranger.to_ascii_uppercase().as_bytes()),
        ] {
            refused(... 400, "ValidationException", ...)

Every row re-encodes a DIFFERENT payload (including an upper-cased resource id, whose hex is still lower case); no row sends `token.to_ascii_uppercase()`, i.e. the minted token re-spelled in upper-case hex, which is the form the service cannot mint and still accepts.

## Steps to Reproduce

1. Create three groups in the seeded identity store (`CreateGroup` x3).
2. Call `ListGroups` with `MaxResults: 1` and no `NextToken`; record the returned `NextToken` T (lower-case hex, e.g. `3031323361626364...`).
3. Call `ListGroups` with `MaxResults: 1` and `NextToken: T.to_ascii_uppercase()`.
4. Expected per `decode_cursor`'s doc (state.rs:1860-1861) and pagination.rs:62-64: a 400 `ValidationException` carrying "NextToken is not a cursor this service issued for this listing" (list_groups.rs:220), because `encode_cursor` (state.rs:1856) can never mint an upper-case hex token.
5. Actual: 200, the walk resumes at the same record T names, because `::hex::decode` accepts upper and mixed case.
6. Repeat with `ListUsers`, `ListGroupMemberships`, `ListGroupMembershipsForMember` and `ListIdentityStores` — all five go through the same `page_of`/`decode_cursor` pair, so all five accept the unmintable token form.
