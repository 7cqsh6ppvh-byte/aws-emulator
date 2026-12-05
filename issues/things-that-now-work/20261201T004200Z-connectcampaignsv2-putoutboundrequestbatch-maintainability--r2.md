Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: 9b7b6a0fee28a9a9e3f35efc561156f3f8c5f508

# The dial-request id rule is stated twice in state.rs and the two statements disagree about which counter mints it

_Filed: 2026-12-01T00:42:00Z_
_Operation: PutOutboundRequestBatch | Class: maintainability_

> _Note: this issue was identified against the code base at commit `9b7b6a0fee28a9a9e3f35efc561156f3f8c5f508`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`crate::state` states the rule "where does a buffered request's id come from?" in two places, and the copies have drifted. The record that holds a dial request (`StoredOutboundRequest::id`) documents the id as "Minted from the campaign's own counter", i.e. one counter per campaign. The code that actually mints it (`ComAmazonawsConnectcampaignsv2Amazonconnectcampaignservicev2State::next_dial_request_id`, the only caller-visible minter, reached from `take_outbound_request`) documents and implements the opposite: a single STORE-WIDE counter (`next_dial_sequence`, a field of the store struct, whose own doc says "The sequence counters stay store-wide"). The sibling record `StoredProfileOutboundRequest::id` — minted by the analogous `next_profile_outbound_request_id` from the analogous store-wide field — states it correctly ("Minted from the store's own counter"), so the same sentence exists in the same file in both the right and the wrong form for the two buffers that share one mechanism.

Nothing on the wire is wrong: `next_dial_request_id` is store-wide, which is what makes "no two dial requests of any campaign share an id" true. The defect is that one of the two statements of that rule is false, so a reader of the record type is told dial ids restart per campaign while a reader of the minter is told they do not — and a later change made against the record's doc (for example assuming per-campaign numbering is safe to reset when a campaign's buffer empties) would break the uniqueness the minter's doc guarantees.

The fix is to make the `StoredOutboundRequest::id` doc state the store-wide counter its minter actually uses, wording it as the profile sibling already does. No response, no stored value and no test changes.

## Evidence

The wrong copy — services/service-com-amazonaws-connectcampaignsv2-amazonconnectcampaignservicev2/src/state.rs:1353-1357:

```
pub struct StoredOutboundRequest {
    /// The `DialRequestId` this request was given. Minted from the campaign's own
    /// counter, never from anything in the request, and within `DialRequestId`'s
    /// pattern `^[-_.a-zA-Z0-9]+$` and its 1..256 length bound.
    pub id: String,
```

The code (and doc) it contradicts — src/state.rs:3359-3369:

```
    /// The id the next outbound request this store takes will carry: a store-wide
    /// sequence number, so no two dial requests of any campaign share an id.
    ///
    /// Minted from the store's own counter, never from anything in the request. The
    /// text is within `DialRequestId`'s pattern `^[-_.a-zA-Z0-9]+$` and its 1..256
    /// length bound.
    fn next_dial_request_id(&mut self) -> String {
        let sequence = self.next_dial_sequence;
        self.next_dial_sequence = self.next_dial_sequence.saturating_add(1);
        format!("dial-{sequence:012}")
    }
```

The counter is a field of the STORE, not of a campaign — src/state.rs:2960-2976:

```
/// The sequence counters stay store-wide: an id or cursor value is minted from one
/// counter whatever region takes it, so no two campaigns, dial requests, profile
/// requests or integrations anywhere in the store share one.
#[derive(Debug, Default)]
pub struct ComAmazonawsConnectcampaignsv2Amazonconnectcampaignservicev2State {
...
    next_dial_sequence: u64,
```

and the minter is what the dial path calls — src/state.rs:3411-3413 inside `take_outbound_request`:

```
        // Only now, past every refusal, is an id minted — so a refused request
        // consumes no id and leaves no gap in the sequence.
        let id = self.next_dial_request_id();
```

The correct form of the same sentence, on the sibling record of the other buffer — src/state.rs:1392-1397:

```
pub struct StoredProfileOutboundRequest {
    /// The `ProfileOutboundRequestId` this request was given. Minted from the store's
    /// own counter, never from anything in the request, and within
    /// `ProfileOutboundRequestId`'s pattern `^[a-zA-Z0-9_\-.]*$` and its 0..256 length
    /// bound.
    pub id: String,
```

Test coverage that pins the ids and the buffers unchanged by a doc-only fix: tests/all/outbound_batch_is_one_rule.rs (drives both batch operations and reads the buffers back through `pending_outbound_requests` / `pending_profile_outbound_requests`), tests/all/buffered_requests_keep_what_was_submitted.rs (asserts the stored dial record for every channel), tests/all/outbound_request_expiration.rs (asserts the dial buffer's contents and the id each request was answered with).

## Steps to Reproduce

1. Open services/service-com-amazonaws-connectcampaignsv2-amazonconnectcampaignservicev2/src/state.rs and read the `StoredOutboundRequest::id` doc at lines 1354-1356: "Minted from the campaign's own counter".
2. Read `ComAmazonawsConnectcampaignsv2Amazonconnectcampaignservicev2State::next_dial_request_id` at lines 3359-3369 and the `next_dial_sequence` field at line 2970: the counter is a field of the store, advanced once per taken request across every campaign and every region.
3. Read the sibling `StoredProfileOutboundRequest::id` doc at lines 1393-1396, which states the same mechanism as "the store's own counter" — the two record docs disagree about one counter.
4. Confirm the code side empirically: onboard an instance, create TWO campaigns in it, `PUT /v2/campaigns/{a}/outbound-requests` then `PUT /v2/campaigns/{b}/outbound-requests`, and observe the returned `successfulRequests[0].id` values are consecutive across the two campaigns (`dial-000000000000`, `dial-000000000001`) rather than restarting per campaign as the record's doc claims.
