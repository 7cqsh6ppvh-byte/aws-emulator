Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: a76ea4c1f90c165fc9e823db1b2a580dc9bcf16e

# A channel's attached resource policy gates nothing: the ingest data plane never evaluates it, while the sibling endpoint policy gates egress

_Filed: 2026-12-01T06:41:06Z_
_Operation: PutChannelPolicy | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `a76ea4c1f90c165fc9e823db1b2a580dc9bcf16e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`PutChannelPolicy` stores the submitted policy document on the channel record, but no code path in this crate ever evaluates it. The only readers of `Channel::policy` are `GetChannelPolicy` (which echoes it back) and `DeleteChannelPolicy` (which clears it). In particular the channel's own data plane — the ingest half served by `serve_ingest` in `src/service.rs` — authorizes a push purely on the PRESENCE of a SigV4 credential plus the declared payload hash, and records the object against the channel without ever consulting `channel.policy`.

The sibling policy writer in the same crate behaves differently: `PutOriginEndpointPolicy` stores a document that `serve_egress` DOES evaluate, through the crate's one policy evaluator `crate::state::policy_allows_anonymous`, refusing the fetch 403 when no statement grants the action to the `*` principal. So the crate already owns the helper and already calls it from one data-plane half; the other half, which serves the resource whose policy `PutChannelPolicy` attaches, skips it.

The consequence is that an attached channel policy is unobservable state: a channel whose policy grants nothing at all (or explicitly denies `mediapackagev2:PutObject` to `*`) accepts a credentialed push exactly as a channel with a permissive policy does, and a caller has no way to tell the two apart other than by reading the document back. The crate's own field documentation records the asymmetry rather than a reason for it: the endpoint's policy field is documented as what "gates the endpoint's egress data plane", while the channel's policy field is documented only as what decides `GetChannelPolicy`'s 404.

## Evidence

Smithy (the document is an access-control document):
- `smithy_query(query="doc", shape="PutChannelPolicy")`: "Attaches an IAM policy to the specified channel. With policies, you can specify who has access to AWS resources and what actions they can perform on those resources. You can attach only one policy with each request."

The sibling path that DOES evaluate its policy — services/service-com-amazonaws-mediapackagev2-mediapackagev2/src/service.rs:739-752 (`serve_egress`):
```rust
        let granted = store.endpoint_at(region, &target).is_some_and(|endpoint| {
            endpoint.policy.as_ref().is_some_and(|attached| {
                crate::state::policy_allows_anonymous(
                    &attached.policy,
                    egress_action(req.method()),
                    &endpoint.arn,
                )
            })
        });
        if !granted {
            return error_response(403, "AccessDenied", ACCESS_DENIED_MESSAGE);
        }
```

The path that skips it — src/service.rs:789-791 and 828-832 (`serve_ingest`), the whole of its authorization:
```rust
    if !carries_sigv4_credential(req) {
        return error_response(403, "AccessDenied", ACCESS_DENIED_MESSAGE);
    }
...
    let mut store = state.lock();
    // Both store bounds are judged under this one hold of the lock, ...
    match store.record_ingested_object(region, &target, body.to_vec()) {
        crate::state::IngestOutcome::Recorded => {}
```
No read of `channel.policy` occurs anywhere in `serve_ingest`.

The write that is never read — src/ops/put_channel_policy.rs:223-227:
```rust
        // One policy per channel: the operation attaches exactly one, so a second call
        // REPLACES the first rather than accumulating. ...
        channel.policy = Some(input.policy);
```

Every reader of the field (grep for `\.policy` under `src/`): src/ops/get_channel_policy.rs:192 (`let Some(policy) = channel.policy.clone()`), src/ops/delete_channel_policy.rs:178 (`channel.policy = None;`), src/ops/put_channel_policy.rs:227 (the write above). `crate::state::policy_allows_anonymous` is called from exactly one place, src/service.rs:741, and from src/state/tests.rs:327-354.

The crate's own field docs state the asymmetry — src/state.rs:1400-1408 (origin endpoint):
"It is also what gates the endpoint's egress data plane (see `crate::service`), and being a sub-resource it takes no part in the endpoint's ETag."
versus src/state.rs:1172-1180 (channel):
"`None` is what makes `GetChannelPolicy` on a never-attached policy a 404, and `DeleteChannelPolicy` what puts it back." — no gating role at all.

Test coverage: tests/all/channel_policy.rs, channel_policy_lifecycle.rs and channel_policy_delete.rs exercise Put/Get/Delete round-trips only; tests/all/origin_endpoint_policy.rs and inverted_deny_statements.rs cover the endpoint policy's effect on the egress plane. No test asserts any effect of a channel policy on the ingest plane, so wiring the check changes no existing assertion about Put/Get/Delete responses.

## Steps to Reproduce

1. CreateChannelGroup, then CreateChannel (input type HLS) so the channel publishes ingest endpoints.
2. Call PutChannelPolicy with a syntactically valid IAM document that grants nothing relevant — e.g. {"Version":"2012-10-17","Statement":[{"Effect":"Deny","Principal":"*","Action":"mediapackagev2:PutObject","Resource":"*"}]}.
3. Call GetChannelPolicy and observe the document is stored and reported back.
4. PUT a small body to one of the channel's published IngestEndpoints[].Url with any SigV4 credential the emulator can verify.
5. Observe HTTP 200 and the object recorded against the channel: the Deny document had no effect. Compare with the origin-endpoint half — fetching a published manifest URL with no PutOriginEndpointPolicy grant is refused 403 by serve_egress through policy_allows_anonymous (src/service.rs:739-752).
