Issue-Severity: MEDIUM
Issue-Gap-Class: error-response
Issue-Commit: 1c657fdce08a7fd849242cf8fc2695b53a80f759

# GetResourcePolicy answers the "ARN doesn't exist" 404 for a custom billing view that DOES exist but has no policy attached

_Filed: 2026-11-29T12:44:00Z_
_Operation: GetResourcePolicy | Class: error-response_

> _Note: this issue was identified against the code base at commit `1c657fdce08a7fd849242cf8fc2695b53a80f759`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

The handler collapses three distinct situations into one modelled `ResourceNotFoundException` (HTTP 404): (a) the ARN names no stored record at all, (b) the ARN names a MANAGED view (the account's PRIMARY view), and (c) the ARN names a stored CUSTOM billing view that exists and is the caller's, but no resource share has attached a policy document to it.

For (b) and (c) the resource the request named DOES exist in this service's own store — `state.lock().billing_views.get(&input.resource_arn)` resolves it on the line immediately above — yet the answer the caller gets is the error whose model documentation states the opposite: `ResourceNotFoundException` is documented as "The specified ARN in the request doesn't exist." The handler even composes the message "The custom billing view does not exist." for an ARN under which a custom billing view IS stored.

The model also provides the representation for "no document attached": `GetResourcePolicyResponse$resourceArn` is `@required` while `policy` is NOT, so a response can carry the resolved ARN and omit `policy`. The handler never uses that shape — `policy: Some(policy)` is the only success path — so the optional member is unreachable and the only answer for an existing-but-unshared view is a 404 claiming the ARN does not exist.

## Evidence

The modelled trigger of the error the handler raises — `smithy_query(query="shape", shape="ResourceNotFoundException")`:
```
"doc": "<p> The specified ARN in the request doesn't exist. </p>"
```

The output shape makes "no document" expressible in a 200 — `smithy_query(query="operation", operation="GetResourcePolicy")`:
```
"output": {"resourceArn": {"target": "ResourceArn", "required": true, ...}, "policy": "PolicyDocument"}
```
(`policy` carries no `required`.)

The handler resolves the ARN against its own store, finds the view, and then raises that 404 anyway — services/service-com-amazonaws-billing-awsbilling/src/ops/get_resource_policy.rs:192-213:
```
        let addresses_custom_view = state
            .lock()
            .billing_views
            .get(&input.resource_arn)
            .is_some_and(|view| !view.is_managed());

        // One refusal for all three cases, because a caller is told the same
        // thing by each: there is no custom billing view carrying a policy at
        // this ARN. Whether the view exists at all is not disclosed here —
        // `GetBillingView` is the read that answers that.
        let policy = addresses_custom_view
            .then(|| crate::state::attached_resource_policy(&*self.engine, &input.resource_arn))
            .flatten()
            .ok_or_else(|| {
                GetResourcePolicyErrorModeled::ResourceNotFoundException(
                    ResourceNotFoundException {
                        message: "The custom billing view does not exist.".to_string(),
```

The only success path, which always carries a document — same file, lines 215-218:
```
        Ok(GetResourcePolicyOutput {
            resource_arn: input.resource_arn,
            policy: Some(policy),
        })
```

The document source answers `None` for a view that is shared but whose shares instantiate no statement, which reaches the same 404 — services/service-com-amazonaws-billing-awsbilling/src/state/resource_policy.rs:91-93:
```
    if statements.is_empty() {
        return None;
    }
```

Test coverage: services/service-com-amazonaws-billing-awsbilling/tests/all/shared_view_resource_policy.rs:275-281 pins the current mapping for a freshly created (therefore existing) custom view:
```
        // Before anything shares it, the view carries no policy at all.
        let (status, body) = get_policy(&router, &view).await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (404, "ResourceNotFoundException"),
            "case {case:?}: a view no share shares carries no policy, got {status} {body:?}"
        );
```
and lines 294-299 pin the same answer for "shares that grant nothing attach no policy". The stated reason of both assertions is only "the view carries no policy" — neither reason addresses the ARN's existence, which is what the quoted Smithy sentence makes the trigger of this error.

## Steps to Reproduce

1. Call `CreateBillingView` with `name="shared-view-0"`, `sourceViews=[<the account's PRIMARY view ARN>]` and note the `arn` it returns — a custom billing view that now exists in the store.
2. Without creating any AWS RAM resource share over that ARN, call `GetResourcePolicy` with `resourceArn=<that arn>`.
3. Observe HTTP 404 `ResourceNotFoundException` with message "The custom billing view does not exist." and `resourceId` set to the ARN, although `GetBillingView` on the same ARN answers 200 with the stored view.
4. Read `smithy_query(query="shape", shape="ResourceNotFoundException")`: its documentation is "The specified ARN in the request doesn't exist." — the ARN in this request does exist.
5. Read `smithy_query(query="operation", operation="GetResourcePolicy")`: `resourceArn` is `@required` in the output and `policy` is not, so the response shape can report a resolved ARN with no attached document; src/ops/get_resource_policy.rs:215-218 never produces that response.
