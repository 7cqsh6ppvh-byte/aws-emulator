Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 995c1eca1f2d052925d7d7ce52a4a15085b12588

# Create and update disagree on whether a still-building latest revision blocks the LatestRevision mode, while the create's comment claims they share one rule

_Filed: 2026-12-07T06:11:41Z_
_Operation: CreateWebFunctionEndpoint | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `995c1eca1f2d052925d7d7ce52a4a15085b12588`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

The crate implements the rule "an endpoint put into `autoDeploymentMode: LatestRevision` must not be left deploying a latest revision that cannot take traffic" TWICE, with two different predicates, and the two write paths therefore answer the same store state differently:

* `CreateWebFunctionEndpoint` calls `crate::state::undeployable_latest_revision_conflict`, which refuses only a latest revision in `Failed` state;
* `UpdateWebFunctionEndpoint` calls `crate::state::latest_revision_switch_conflict`, which refuses any latest revision that is not `Active` — `Pending` included.

So while a function's latest revision is still building, creating an endpoint in the auto-deployment mode is accepted (202) and switching an existing endpoint into exactly the same mode on the same function at the same instant is refused (409 ConflictException). The create path's own comment asserts the opposite — that it applies the rule "exactly as the switch into the mode is on the update path", and it names `undeployable_latest_revision_conflict` as the function the update path uses, which is not the function the update path calls. The two helpers also state contradictory reasons for the same condition in the same file: one says routing onto a not-yet-ready revision "would route the endpoint's traffic onto a revision that cannot take it: a conflict", the other says a revision that is still BUILDING "is not refused here ... the clock moves that revision on by itself". One of the two paths is wrong; the comment proves the author intended them to agree.

## Evidence

The create path and its parity claim — `services/service-com-amazonaws-lambdaweb-lambdaweb/src/ops/create_web_function_endpoint.rs:397-405`:
```
    // Creating the endpoint IN the auto-deployment mode deploys the function's LATEST
    // revision — the revision that mode promises to serve — so the create is refused while
    // that revision's build has failed, exactly as the switch into the mode is on the
    // update path ([`crate::state::undeployable_latest_revision_conflict`]).
    if mode == crate::state::AUTO_DEPLOYMENT_MODE_LATEST_REVISION {
        if let Some(message) = crate::state::undeployable_latest_revision_conflict(function) {
            return Err(conflict(message));
        }
    }
```
and `create_web_function_endpoint.rs:389-392`: "so a create that would leave the endpoint deploying such a revision is refused with the same conflict **whichever way the request reaches it**."

The update path does NOT call that function — `src/ops/update_web_function_endpoint.rs:414-417`:
```
            if switches_to_latest_revision(endpoint, input.auto_deployment_mode.as_deref()) {
                if let Some(message) = crate::state::latest_revision_switch_conflict(function) {
                    return Err(conflict(message));
                }
```

The two predicates, in one file — `src/state/endpoints.rs:555-561`:
```
pub fn latest_revision_switch_conflict(function: &WebFunction) -> Option<String> {
    let newest = function.latest_revision()?;
    if newest.state == RevisionState::Active {
        return None;
    }
    Some(not_deployable_message("latest revision", newest))
}
```
versus `src/state/endpoints.rs:629-633`:
```
pub fn undeployable_latest_revision_conflict(function: &WebFunction) -> Option<String> {
    let newest = function.latest_revision()?;
    (newest.state == RevisionState::Failed)
        .then(|| not_deployable_message("latest revision", newest))
}
```
with contradictory stated reasons: `endpoints.rs:543-547` ("putting an endpoint into that mode while the newest revision is still building ... would route the endpoint's traffic onto a revision that cannot take it: a conflict with the current state of the resource") against `endpoints.rs:621-623` ("A revision that is still BUILDING is not refused here ... the clock moves that revision on by itself, so the endpoint is routed onto it once it is ready").

Test coverage pins each side separately — `tests/all/endpoint_routing_deployability.rs:855-860` (`a_create_in_the_auto_deployment_mode_is_accepted_while_the_latest_revision_builds`) and `tests/all/revision_build_outcome.rs:980-983` (`the_latest_revision_switch_conflict_reports_a_revision_that_is_still_building`) — so no test covers the two paths against each other, which is how the divergence survived.

## Steps to Reproduce

1. PUT /2025-03-07/web-functions with {"functionName":"ad-mode","revisionConfig":{"buildConfig":...,"serviceConfig":{"executionRoleArn":...}}} -> 202; the initial revision is reported `Pending`.
2. Without waiting, PUT /2025-03-07/web-functions/ad-mode/endpoints with {"endpointName":"ep-a","endpointType":"HomeRegion","authType":"ApplicationManaged","autoDeploymentMode":"LatestRevision"} -> 202 (undeployable_latest_revision_conflict refuses only `Failed`).
3. Create a second endpoint with {"autoDeploymentMode":"Disabled"} and wait for it to be Active; POST /2025-03-07/web-functions/ad-mode/revisions to add a new revision.
4. Without waiting, PATCH /2025-03-07/web-functions/ad-mode/endpoints/ep-b with {"autoDeploymentMode":"LatestRevision"} -> 409 ConflictException "The latest revision <id> is in Pending state and cannot be deployed."
5. Compare: the same store condition (latest revision `Pending`, endpoint to be in `LatestRevision` mode) is a 202 on the create path and a 409 on the update path, although create_web_function_endpoint.rs:399-400 states both paths apply `undeployable_latest_revision_conflict`.
