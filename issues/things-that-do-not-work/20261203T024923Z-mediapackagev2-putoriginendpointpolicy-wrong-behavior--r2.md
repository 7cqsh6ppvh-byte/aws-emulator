Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 8ee11c64dafb058e206ff42ebe1667a46316af08

# An endpoint's stored CdnAuthConfiguration gates nothing: serve_egress reads only the policy half of the same record it holds

_Filed: 2026-12-03T02:49:23Z_
_Operation: PutOriginEndpointPolicy | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `8ee11c64dafb058e206ff42ebe1667a46316af08`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`PutOriginEndpointPolicy` stores a single `EndpointPolicy` record on the origin endpoint, carrying BOTH halves of what the operation submits: the IAM `Policy` document and the optional `CdnAuthConfiguration` (`CdnIdentifierSecretArns` + `SecretsRoleArn`). The egress data plane resolves that one record and then consults ONE of its two fields.

`serve_egress` takes `endpoint.policy.as_ref()` — an `&EndpointPolicy` — and passes `attached.policy` to `crate::state::policy_allows_anonymous`. It never looks at `attached.cdn_auth_configuration`. A repo-wide grep for the field finds exactly two sites: the write in `PutOriginEndpointPolicy` and the echo in `GetOriginEndpointPolicy`. No rule, predicate or data-plane gate reads it.

The consequence is that enabling CDN authorization on an endpoint is unobservable state. An endpoint whose attached policy grants `mediapackagev2:GetObject` to `*` AND declares a `CdnAuthConfiguration` serves an anonymous fetch of its published manifest URL exactly as an endpoint with no CDN authorization at all does — the fetch presents nothing the endpoint's CDN-identifier secrets could be matched against, and the plane neither asks for nor notices that. A caller has no way to tell an endpoint with CDN authorization enabled from one without, other than by reading the block back out of `GetOriginEndpointPolicy`.

This is the same asymmetry inside one record that the crate already treats as a defect one level up (the open `PutChannelPolicy` issue: a channel's stored policy gates nothing while the sibling endpoint policy gates egress) — except here the ignored field and the honoured field are members of the SAME stored struct, read in the same `is_some_and` closure, and the handler that writes them documents them as travelling together.

The crate validates the block hard before storing it (`cdn_auth_rejection` resolves every secret ARN against the emulator's own account and the request's Region, refuses duplicates, and refuses a `SecretsRoleArn` that is not an IAM role ARN), so the stored value is one the service could act on — it is simply never acted on.

## Evidence

MODEL — the block's own documentation states what it is FOR, i.e. it is an access gate, not a label:

`smithy_query(query="shape", shape="CdnAuthConfiguration")`:
  shape doc: "The settings to enable CDN authorization headers in MediaPackage."
  member `CdnIdentifierSecretArns`: "The ARN for the secret in Secrets Manager that your CDN uses for authorization to access the endpoint."
  member `SecretsRoleArn`: "The ARN for the IAM role that gives MediaPackage read access to Secrets Manager and KMS for CDN authorization."

`smithy_query(query="doc", shape="PutOriginEndpointPolicyRequest", member="CdnAuthConfiguration")`:
  "The settings for using authorization headers between the MediaPackage endpoint and your CDN."

REPO, the record that holds both halves — services/service-com-amazonaws-mediapackagev2-mediapackagev2/src/state.rs:1421-1428:
```rust
/// A policy attached to an origin endpoint: the policy document, plus the optional CDN
/// authorization settings submitted with it (the two travel together on every
/// `PutOriginEndpointPolicy`/`GetOriginEndpointPolicy` pair).
#[derive(Debug, Clone)]
pub struct EndpointPolicy {
    pub policy: String,
    pub cdn_auth_configuration: Option<CdnAuthConfiguration>,
}
```
and the field doc that names the gating role of the record as a whole — src/state.rs:1400-1408:
```rust
    /// The resource policy attached to this origin endpoint, or `None` while none is.
    ...
    /// It is also what
    /// gates the endpoint's egress data plane (see `crate::service`), and being a
    /// sub-resource it takes no part in the endpoint's ETag.
    pub policy: Option<EndpointPolicy>,
```

REPO, the gate that reads the record and uses one field — src/service.rs:738-752:
```rust
    let store = state.lock();
    let granted = store.endpoint_at(region, &target).is_some_and(|endpoint| {
        endpoint.policy.as_ref().is_some_and(|attached| {
            crate::state::policy_allows_anonymous(
                &attached.policy,
                egress_action(req.method()),
                // The resource the request addresses, which a statement's `Resource`
                // is matched against: the endpoint the published URL names.
                &endpoint.arn,
            )
        })
    });
    if !granted {
        return error_response(403, "AccessDenied", ACCESS_DENIED_MESSAGE);
    }
```
`attached` is the whole `EndpointPolicy`; only `attached.policy` is read. The function's own doc (src/service.rs:694-701) likewise accounts for one half only: "The origin endpoint's resource policy decides, against the action the request's method needs ([`egress_action`]): without a grant to the `*` principal the fetch is refused `403` ... With the grant the fetch is authorized and the object is resolved" — CDN authorization is not mentioned anywhere in it.

REPO, the write — src/ops/put_origin_endpoint_policy.rs:246-249:
```rust
        endpoint.policy = Some(crate::state::EndpointPolicy {
            policy: input.policy,
            cdn_auth_configuration: input.cdn_auth_configuration,
        });
```
and the validation the crate already does on it — src/ops/put_origin_endpoint_policy.rs:199-205:
```rust
        if let Some(configuration) = input.cdn_auth_configuration.as_ref() {
            if let Some(rejection) = crate::state::cdn_auth_rejection(configuration, &region) {
                return Err(
                    PutOriginEndpointPolicyErrorModeled::ValidationException(rejection).into(),
                );
            }
        }
```

EVERY reader of the field — `grep -n '\.cdn_auth_configuration' src/` returns exactly:
- src/ops/put_origin_endpoint_policy.rs:248 (the write above)
- src/ops/get_origin_endpoint_policy.rs:234 `cdn_auth_configuration: attached.cdn_auth_configuration.clone(),` (the echo)
Nothing else in `src/` reads it; `src/service.rs:742` is the only call site of `policy_allows_anonymous` and it passes `attached.policy` alone.

TEST COVERAGE: the only suites that mention CDN authorization assert storage and round-trip, never a data-plane effect — tests/all/origin_endpoint_policy.rs:328-413 (put then read back the block), tests/all/caller_supplied_arns.rs:265-345 (the ARN refusals), tests/all/sub_resource_content_scope.rs:59-67,463-476 (that attaching it does not change the endpoint's own ETag/ModifiedAt). The data-plane suites that DO drive egress (tests/all/rejection_rule_and_negative_paths.rs, tests/all/inverted_deny_statements.rs, tests/all/published_data_plane_urls.rs) attach no `CdnAuthConfiguration` at all — grep for `cdn` in them returns nothing — so no existing test pins the current ignore-it behaviour or asserts any egress answer for an endpoint with CDN authorization enabled.

## Steps to Reproduce

1. CreateChannelGroup `grp`, CreateChannel `grp/chn` (InputType HLS), CreateOriginEndpoint `grp/chn/ep` with ContainerType TS and one HLS manifest named `index`; note the manifest URL the create reports.
2. Call PutOriginEndpointPolicy on `grp/chn/ep` with a policy that grants egress to everyone — {"Version":"2012-10-17","Statement":[{"Effect":"Allow","Principal":"*","Action":"mediapackagev2:GetObject","Resource":"*"}]} — AND a `CdnAuthConfiguration` naming a Secrets Manager secret ARN in the emulator's own account/Region plus an IAM role ARN (the forms `cdn_auth_rejection` accepts).
3. Call GetOriginEndpointPolicy: the block is stored and echoed back, so the endpoint reports CDN authorization as enabled.
4. GET the published manifest URL anonymously, with no CDN identifier header of any kind.
5. Observe the request is authorized: `serve_egress` answers 404 "No content is available at this origin endpoint yet" (the post-authorization answer), not the 403 `AccessDenied` an un-granted fetch gets. The response is byte-identical to the one the same endpoint gives when the PutOriginEndpointPolicy carried NO `CdnAuthConfiguration` at all.
6. For the contrast inside the same record: drop the `Allow` statement from the policy document (keeping the CdnAuthConfiguration) and repeat the fetch — now `serve_egress` refuses 403 through `policy_allows_anonymous` (src/service.rs:739-752). One half of the stored `EndpointPolicy` changes the answer; the other half never can.
