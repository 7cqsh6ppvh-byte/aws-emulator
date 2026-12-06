Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 01697933fd68a27f7e56a11dec0ac9aac2564274

# A workspace in a running free trial reports freeTrialConsumed=true beside a future freeTrialExpiration, and the crate's own trial gate disagrees

_Filed: 2026-12-02T08:03:26Z_
_Operation: DescribeWorkspace | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `01697933fd68a27f7e56a11dec0ac9aac2564274`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

Every projection of a workspace computes `freeTrialConsumed` through `Workspace::has_consumed_free_trial()`, which ORs in "the workspace currently HOLDS a free-trial licence". So from the instant `AssociateLicense` grants an `ENTERPRISE_FREE_TRIAL`, `DescribeWorkspace` (and `ListWorkspaces`, and every 202 that returns a `WorkspaceDescription`) reports `freeTrialConsumed: true` while reporting `freeTrialExpiration` one full `FREE_TRIAL_PERIOD` (30 days) in the FUTURE. The model's own two sentences make that one response self-contradictory: `freeTrialExpiration` is reported only "If this workspace is currently in the free trial period", while `freeTrialConsumed` says the workspace "has already fully used its free trial" — a trial that ends in 30 days has not been fully used.

The crate holds two different readings of the same question and the handler that DECIDES on it uses the other one. `Workspace::settle` sets the stored `free_trial_consumed` flag to `true` only once the expiration instant has passed ("A free trial is over at the instant it ends"), and `AssociateLicense` gates a further trial on that raw flag — which is still `false` during the trial — not on `has_consumed_free_trial()`. So the service answers "yes, fully used" to a reader while answering "no, not used" to itself, for the same workspace at the same instant. A client that branches on `freeTrialConsumed` to tell "a trial is running" from "the trial is spent" cannot: the field carries the same value in both states, and the only field that distinguishes them is the one whose own doc is conditioned on the state the first field denies.

## Evidence

The model sentence the computed value contradicts — `smithy_query(query="doc", shape="WorkspaceDescription", member="freeTrialConsumed")`:
```
<p>Specifies whether this workspace has already fully used its free trial for Grafana Enterprise.</p>
```
and the member reported beside it — `smithy_query(query="doc", shape="WorkspaceDescription", member="freeTrialExpiration")`:
```
<p>If this workspace is currently in the free trial period for Grafana Enterprise, this value specifies when that free trial ends.</p>
```

The code that reports both, services/service-com-amazonaws-grafana-awsgrafanacontrolplane/src/state.rs:835 and :843-847:
```
            free_trial_consumed: Some(self.has_consumed_free_trial()),
```
```
            // Reported for a workspace that is currently IN a free trial, which is
            // what holding a free-trial licence is.
            free_trial_expiration: self
                .free_trial_expiration
                .map(::aws_smithy_types::DateTime::from),
```

The reading that makes it true too early — src/state.rs:515-518:
```
    pub fn has_consumed_free_trial(&self) -> bool {
        self.free_trial_consumed
            || self.license_type.as_deref() == Some(LICENSE_ENTERPRISE_FREE_TRIAL)
    }
```

The crate's OTHER reading of the same question — the clock only records consumption once the trial has actually ended, src/state.rs:493-504:
```
        // A free trial is over at the instant it ends, whether or not anybody
        // called: from then on the workspace holds no licence, and the trial it
        // has now fully used stays consumed.
        if self
            .free_trial_expiration
            .is_some_and(|expiration| now >= expiration)
        {
            self.free_trial_consumed = true;
```
and the handler that decides on a further trial reads that raw flag, NOT the reported value — src/ops/associate_license.rs:226-228:
```
        if input.license_type == crate::state::LICENSE_ENTERPRISE_FREE_TRIAL
            && workspace.free_trial_consumed
        {
```
`DescribeWorkspace` is the read that publishes the pair — src/ops/describe_workspace.rs:172-175:
```
        match store.settled_mut(&input.workspace_id, now) {
            Some(workspace) => Ok(DescribeWorkspaceOutput {
                workspace: workspace.to_description(&authority),
            }),
```

Test coverage: the current pairing is asserted, but with no reason stated for it — tests/all/state_roundtrip/workspace_license.rs:731-741 pins a FIRST free-trial association as both "in a free trial" and "consumed":
```
        AssociationRow {
            case: "a free trial onto a workspace holding none, naming no token",
            prior: None,
            requested: ENTERPRISE_FREE_TRIAL,
            token: None,
            license_after: ENTERPRISE_FREE_TRIAL,
            token_after: None,
            in_free_trial_after: true,
            free_trial_consumed_after: true,
```
and workspace_license.rs:931-949 reads both members back off `DescribeWorkspace` in one assertion. The only reason stated anywhere is the state doc at src/state.rs:512-514 ("A workspace HOLDING a free-trial licence is using that trial"), which the model's "already FULLY used" sentence contradicts.

## Steps to Reproduce

1. Start the emulator with this service mounted.
2. POST /workspaces with {"accountAccessType":"CURRENT_ACCOUNT","permissionType":"CUSTOMER_MANAGED","authenticationProviders":["AWS_SSO"]}; wait until DescribeWorkspace reports status ACTIVE and note the id.
3. POST /workspaces/{id}/licenses/ENTERPRISE_FREE_TRIAL (no Grafana-Token header) — observe 202.
4. GET /workspaces/{id} — observe the SAME response carries freeTrialExpiration ~30 days in the future (so, per the model, the workspace "is currently in the free trial period") AND freeTrialConsumed: true (so, per the model, it "has already fully used its free trial").
5. Observe the service does not believe its own report: POST /workspaces/{id}/licenses/ENTERPRISE_FREE_TRIAL again is NOT refused with "has already fully used its Grafana Enterprise free trial" (src/ops/associate_license.rs:226 reads the raw flag, still false), while a workspace whose trial really has run out (src/state.rs:500 sets the flag) is refused with exactly that message — and both workspaces report freeTrialConsumed: true.
