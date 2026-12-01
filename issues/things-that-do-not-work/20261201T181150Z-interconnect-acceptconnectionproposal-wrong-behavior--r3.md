Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 868e4288ce7e443643c5642aba696bbe643bf960

# The idempotent-acceptance replay is judged after a tag-bound check that reads the live record, so a byte-identical retry can be refused for what UntagResource/TagResource did since

_Filed: 2026-12-01T18:11:50Z_
_Operation: AcceptConnectionProposal | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `868e4288ce7e443643c5642aba696bbe643bf960`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`AcceptConnectionProposal`'s store judgement runs the merged-tag-set bound against the CURRENT record (`connection.tags`) BEFORE it reaches the already-accepted replay branch. The handler's own rule for that branch is that a repeat is judged against the request the acceptance was made with and not against the record, precisely because the sibling writers of those members (`UpdateConnection`, `UntagResource`) go on changing it — yet the check ordered ahead of the branch is a verdict about the record's current shape, and it is a refusal, so the replay is never reached.

Concretely: accept a proposal with `tags: {"a":"1"}` (the record now holds one tag and the acceptance records that tag set), then `UntagResource` key `a`, then `TagResource` 50 fresh keys (`MAX_TAGS_PER_RESOURCE` is 50, state.rs:1622). A byte-identical retry of the very same `AcceptConnectionProposal` is now answered `InterconnectValidationException` (HTTP 400, "a connection holds at most 50 tags, and this request would leave it with 51") instead of the connection that acceptance made — a refusal produced by what the two sibling tag writers did to the record after the acceptance, which is the exact hazard the comment above the replay branch names and says this operation is not subject to.

The crate's sibling idempotent path orders this correctly: `CreateConnection` resolves its `clientToken` replay FIRST, ahead of every store-dependent verdict (environment, environment state, bandwidth availability, remoteAccount, attach point), so no resource verdict can mask or displace the replay. `AcceptConnectionProposal` puts one store-dependent verdict in front of its replay. (This is a residue of the already-fixed replay defect, which changed WHAT the repeat is compared against — `IdempotentAcceptance::matches` — but left the record-dependent tag bound ordered ahead of that comparison.)

## Evidence

The record-dependent refusal, ordered first — services/service-com-amazonaws-interconnect-interconnect/src/ops/accept_connection_proposal.rs:287-306:
```
    // The tag set the accepted connection would be LEFT holding, judged once the
    // proposal is resolved by the one rule every writer of a connection's tags uses:
    // ... and no more entries than a
    // resource holds once the write is merged.
    if let Some(message) = input
        .tags
        .as_ref()
        .and_then(|tags| crate::state::tag_write_violation(connection.tags.as_ref(), tags))
    {
        return Err(
            AcceptConnectionProposalErrorModeled::InterconnectValidationException(
                InterconnectValidationException { message },
            )
            .into(),
        );
    }
```

The rule it breaks, stated in the same function immediately below it — accept_connection_proposal.rs:338-348:
```
    // The repeat is judged against the request the acceptance was MADE with and not
    // against the record it wrote, because the record is the sibling writers'
    // (`UpdateConnection` reassigns its description, `UntagResource` removes keys from
    // its tags) while the acceptance is not: idempotency is about the request that was
    // made, not about the resource's current shape
    // (`crate::state::IdempotentAcceptance`), the same rule the sibling replay index of
    // this crate is held to.
    if let Some(accepted) = &stored.accepted_proposal {
        if accepted.matches(input) {
            return Ok(StoreVerdict::AlreadyAccepted(Box::new(connection.clone())));
```

The same claim in the handler's own doc — accept_connection_proposal.rs:418-423:
```
    /// what the ACCEPTANCE asked for is recorded beside the record it wrote
    /// (`crate::state::IdempotentAcceptance`). A repeat carrying
    /// what that acceptance carried is answered with the connection it made, whatever
    /// the sibling writers of those same members have done to the record since;
    /// idempotency is about the request that was made, not about the resource's current
    /// shape.
```

The sibling idempotent path that orders its replay ahead of every store verdict — services/service-com-amazonaws-interconnect-interconnect/src/ops/create_connection.rs:275-290 (first statement of `judge_against_store`, before the environment at :302, the environment state at :311, the bandwidth at :328 and the attach point at :380):
```
    if let Some(token) = input.client_token.as_deref() {
        if let Some((created, stored)) = store.idempotent_create_in(region, token) {
            if !created.matches(input) {
                return Err(...);
            }
            return Ok(StoreVerdict::Replay(stored.connection.clone()));
        }
    }
```

The bound that makes the refusal reachable — services/service-com-amazonaws-interconnect-interconnect/src/state.rs:1622 and the message built at state.rs:1664-1669:
```
pub const MAX_TAGS_PER_RESOURCE: usize = 50;
```
```
    let merged = merged_tag_count(existing, incoming);
    if merged > MAX_TAGS_PER_RESOURCE {
        return Some(format!(
            "{REFUSAL_ENVELOPE}a {ARN_RESOURCE_TYPE} holds at most {MAX_TAGS_PER_RESOURCE} tags, and this request would leave it with {merged}"
        ));
```

Test coverage: the replay rule itself is pinned by tests/all/accept_connection_proposal.rs and by tests/all/tag_merge_is_shared.rs / tests/all/resource_tags.rs for the tag writers, but no test drives a byte-identical acceptance retry after the record's tag set has been rewritten by `UntagResource` + `TagResource`, which is why the ordering survives.

## Steps to Reproduce

1. Boot the emulator and CreateConnection on a published Environment, so a proposal (activationKey) exists.
2. AcceptConnectionProposal with that activationKey, a valid attachPoint and `tags: {"a": "1"}` — 200; the record holds one tag and `accepted_proposal` records that request.
3. UntagResource on the connection's ARN with `tagKeys: ["a"]` — 200; the record now holds no tags.
4. TagResource on the same ARN with 50 fresh keys (k1..k50) — 200; the record now holds 50 tags, the bound of state.rs:1622.
5. Replay the EXACT same AcceptConnectionProposal request from step 2 (same activationKey, same attachPoint, same `tags: {"a":"1"}`).
6. Observe HTTP 400 InterconnectValidationException "…a connection holds at most 50 tags, and this request would leave it with 51" instead of the connection that acceptance made.
7. Confirm the cause: accept_connection_proposal.rs:295-306 judges the merged set against the LIVE record and returns a refusal before the already-accepted branch at :345-348 is reached, although the comment at :338-344 and the handler doc at :418-423 both say a repeat is judged against the request and answered "whatever the sibling writers of those same members have done to the record since" — and the sibling replay in create_connection.rs:275-290 is resolved ahead of every store-dependent verdict.
