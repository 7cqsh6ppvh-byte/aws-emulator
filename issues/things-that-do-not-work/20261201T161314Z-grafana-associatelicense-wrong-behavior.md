Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: c86ebb9e809af92267f0f4c8c5d3eaffb9f958bc

# A repeated ENTERPRISE_FREE_TRIAL association that differs only in the Grafana-Token header restarts the free-trial span

_Filed: 2026-12-01T16:13:14Z_
_Operation: AssociateLicense | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `c86ebb9e809af92267f0f4c8c5d3eaffb9f958bc`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`AssociateLicense` is meant to hand a workspace exactly one Grafana Enterprise free trial: the handler refuses a free trial for a workspace that has used one up, and its own comment states that naming the trial the workspace is already in "is the association it already has rather than a second trial". The state module says the same from its side: "a repeated association neither restarts the upgrade the first one began nor gives a free trial a second span".

But the "same association" test in `Workspace::associate_license` compares BOTH the licence type and the Grafana Labs token, and the `Grafana-Token` header is optional for a free trial (only `ENTERPRISE` is required to carry one). So a second `POST /workspaces/{id}/licenses/ENTERPRISE_FREE_TRIAL` that differs from the first only in that header is not recognised as the association the workspace already holds: it falls through the equality guard and rewrites the whole licence record, including `free_trial_expiration = now + FREE_TRIAL_PERIOD`. The instant the first trial was due to end is overwritten and the workspace gets a fresh 30-day trial span — a second trial span, which is exactly what both doc comments say cannot happen. The same write also sets `free_trial_consumed = true` (because the workspace was holding a free trial), so the workspace is simultaneously recorded as having fully used its trial and running a trial that ends 30 days from the second call, and `DescribeWorkspace` reports that pair.

The gate that is supposed to stop a second trial cannot catch this, because it is evaluated BEFORE the write: on the second call `free_trial_consumed` is still `false`, so the only effect of the consumption flag is to refuse a THIRD call — after the extra span has already been granted and the original expiry lost.

## Evidence

Side 1 — the rule the handler states, services/service-com-amazonaws-grafana-awsgrafanacontrolplane/src/ops/associate_license.rs:220-228:
```
        // A workspace gets ONE free trial of Grafana Enterprise:
        // `WorkspaceDescription$freeTrialConsumed` reports "whether this workspace has
        // already fully used its free trial", and a trial that has been used up is not
        // handed back — by a removal or by a further association. A workspace still IN its
        // trial is a different matter: the licence it holds is that trial, so naming it
        // again is the association it already has rather than a second trial.
        if input.license_type == crate::state::LICENSE_ENTERPRISE_FREE_TRIAL
            && workspace.free_trial_consumed
        {
```
and the same rule in the state module, src/state.rs:500-506:
```
    /// A workspace holds at most one licence, so associating one replaces whatever it
    /// held: the licence, the token that ties it to a Grafana Labs account and — for a
    /// free trial — the instant that trial ends ([`FREE_TRIAL_PERIOD`]) are one
    /// record, written whole. Associating exactly what the workspace already holds
    /// changes nothing, so a repeated association neither restarts the upgrade the
    /// first one began nor gives a free trial a second span; and a free trial the
    /// workspace was in stays consumed once something replaces it.
```

Side 2 — the code breaks it, src/state.rs:513-529 (the equality guard includes the token, and the span is rewritten unconditionally once it is passed):
```
        if self.license_type.as_deref() == Some(license_type)
            && self.grafana_token == grafana_token
        {
            return false;
        }
        // A free trial this workspace was IN has been used, and it is not handed
        // back by what replaces it any more than by a removal
        // ([`Workspace::has_consumed_free_trial`]): the consumption is recorded
        // before the new licence is written over it.
        self.free_trial_consumed = self.has_consumed_free_trial();
        self.license_type = Some(license_type.to_string());
        self.grafana_token = grafana_token;
        // Only a free trial ENDS on its own: ...
        self.free_trial_expiration =
            (license_type == LICENSE_ENTERPRISE_FREE_TRIAL).then(|| now + FREE_TRIAL_PERIOD);
        true
```
The span it writes is the full trial period, src/state.rs:119:
```
pub const FREE_TRIAL_PERIOD: Duration = Duration::from_secs(30 * 24 * 60 * 60);
```
and the handler reaches it with the request's header, src/ops/associate_license.rs:251:
```
        if workspace.associate_license(&input.license_type, input.grafana_token, now) {
```
The header is optional for a free trial — only `ENTERPRISE` is required to carry one, src/ops/associate_license.rs:190:
```
        if input.license_type == crate::state::LICENSE_ENTERPRISE && input.grafana_token.is_none() {
```

Test coverage: no test sends a free trial twice with differing tokens. tests/all/state_roundtrip/workspace_license.rs:799-809 pins only the no-token repeat, which must keep writing nothing:
```
        AssociationRow {
            case: "the free trial the workspace is already in, named again",
            prior: Some((ENTERPRISE_FREE_TRIAL, None)),
            requested: ENTERPRISE_FREE_TRIAL,
            token: None,
            license_after: ENTERPRISE_FREE_TRIAL,
            token_after: None,
            in_free_trial_after: true,
            free_trial_consumed_after: true,
            writes: false,
        },
```
and workspace_license.rs:777-787 pins the differing-token repeat only for `ENTERPRISE`, which carries no trial span:
```
        AssociationRow {
            case: "a different Grafana Labs token for the licence the workspace holds",
            prior: Some((ENTERPRISE, Some(FIRST_GRAFANA_TOKEN))),
            requested: ENTERPRISE,
            token: Some(SECOND_GRAFANA_TOKEN),
```
The span assertion (workspace_license.rs:980-984, `(span - FREE_TRIAL_PERIOD.as_secs_f64()).abs() < 1.0`) only ever covers a FIRST association, so no existing test pins the restart described here.

## Steps to Reproduce

1. Start the emulator with this service mounted.
2. POST /workspaces with {"accountAccessType":"CURRENT_ACCOUNT","permissionType":"CUSTOMER_MANAGED","authenticationProviders":["AWS_SSO"]} and wait until DescribeWorkspace reports status ACTIVE; note the id.
3. POST /workspaces/{id}/licenses/ENTERPRISE_FREE_TRIAL with NO Grafana-Token header — observe 202 and record the returned workspace.freeTrialExpiration (it is the create instant + state::FREE_TRIAL_PERIOD).
4. Wait any interval (seconds suffice; in a real timeline this is days into the trial).
5. POST /workspaces/{id}/licenses/ENTERPRISE_FREE_TRIAL again, this time with header `Grafana-Token: glc-token-one` — observe 202, and observe workspace.freeTrialExpiration has MOVED FORWARD to this call's instant + FREE_TRIAL_PERIOD: the trial the first call started has been replaced by a second 30-day span, which src/state.rs:504-506 and src/ops/associate_license.rs:224-225 both say cannot happen.
6. GET /workspaces/{id} — observe licenseType ENTERPRISE_FREE_TRIAL with freeTrialExpiration 30 days out, while the stored record now also carries free_trial_consumed = true (written at state.rs:522 by step 5).
7. POST /workspaces/{id}/licenses/ENTERPRISE_FREE_TRIAL with header `Grafana-Token: glc-token-two` — observe 400 ValidationException "has already fully used its Grafana Enterprise free trial", i.e. the gate only fires after the extra span was already granted and the first expiry lost.
