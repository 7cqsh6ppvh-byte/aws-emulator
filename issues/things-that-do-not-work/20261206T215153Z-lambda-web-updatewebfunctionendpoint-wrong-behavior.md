Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: e24582bdf5eadbb2e17da9b2a6cac93db78f6f7b

# The connector/endpoint-type rule is judged against revisionWeights the mode switch discards, so a legal LatestRevision switch is refused 400

_Filed: 2026-12-06T21:51:53Z_
_Operation: UpdateWebFunctionEndpoint | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `e24582bdf5eadbb2e17da9b2a6cac93db78f6f7b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`UpdateWebFunctionEndpoint` applies two rules about "which revisions will this endpoint serve after the write?" inside the same guarded block, and they disagree about which revisions those are.

The DEPLOYABILITY rule (handler lines 409-424) branches explicitly: when the request switches the endpoint into `LatestRevision` mode, it judges the revision the MODE picks (`latest_revision_switch_conflict`) and deliberately does NOT judge the `revisionWeights` the request named; only when the request does not take that switch are the named weights judged. Its own comment states the reason.

The CONNECTOR rule in `refuse_unservable_revisions` (handler lines 298-318) does not take that branch. It reads the connector off the NAMED weights first and only falls back to the mode's revision when the named weights carry none (`if connector.is_none() && switches_to_latest_revision(..)`). So on an update that both names weights and turns the mode on, it judges revisions that `update_endpoint` is about to throw away: `turns_the_mode_on` clears `auto_deployed_revision_id`, and `deploy_latest_revision()` then replaces the stored weights with the newest BUILT revision (endpoints.rs:1081-1091, state.rs:476-499).

Result: a `MultiRegion`/`PerRegion` endpoint update that names a connector-pinned revision in `revisionWeights` and simultaneously sets `autoDeploymentMode: LatestRevision` is refused 400 `ValidationException`, even though the write would have routed the endpoint onto the newest built revision, which carries no connector and is a routing the same rule allows. The crate already owns the helper that answers this question once — `crate::state::routing_follows_the_mode` (endpoints.rs:647-650), which the sibling create path calls at create_web_function_endpoint.rs:411 — and this path never calls it.

## Evidence

The deployability rule branches on the switch and skips the named weights — services/service-com-amazonaws-lambdaweb-lambdaweb/src/ops/update_web_function_endpoint.rs:409-424:
```
            // Switching the endpoint onto the newest revision is only a change the
            // service can make while that revision is ready to serve traffic. Where the
            // request does NOT take that switch, the `revisionWeights` it names are the
            // routing the endpoint is left serving instead, so they are held to the same
            // rule: a revision whose build failed takes no traffic either way.
            if switches_to_latest_revision(endpoint, input.auto_deployment_mode.as_deref()) {
                if let Some(message) = crate::state::latest_revision_switch_conflict(function) {
                    return Err(conflict(message));
                }
            } else if let Some(requested) = input.revision_weights.as_deref() {
                if let Some(message) =
                    crate::state::undeployable_weight_conflict(function, requested)
```

The connector rule, called one line earlier (update_web_function_endpoint.rs:408 `refuse_unservable_revisions(function, endpoint, &input)?;`), does not — services/service-com-amazonaws-lambdaweb-lambdaweb/src/ops/update_web_function_endpoint.rs:303-317:
```
    let mut connector = input
        .revision_weights
        .as_deref()
        .and_then(|requested| crate::state::served_network_connector(function, requested));
    if connector.is_none()
        && switches_to_latest_revision(endpoint, input.auto_deployment_mode.as_deref())
    {
        connector = function
            .newest_built_revision()
            .and_then(crate::state::revision_network_connector);
    }
    match crate::state::connector_endpoint_type_violation(&endpoint.endpoint_type, connector) {
        Some(message) => Err(validation(message)),
```

That the named weights are discarded by the very write this refusal guards — services/service-com-amazonaws-lambdaweb-lambdaweb/src/state/endpoints.rs:1081-1091:
```
        let turns_the_mode_on = update.auto_deployment_mode.as_deref()
            == Some(AUTO_DEPLOYMENT_MODE_LATEST_REVISION)
            && endpoint.auto_deployment_mode != AUTO_DEPLOYMENT_MODE_LATEST_REVISION;
        let sets_the_routing = update.revision_weights.is_some();
        endpoint.apply(update, now);
        if turns_the_mode_on {
            endpoint.auto_deployed_revision_id = None;
        } else if sets_the_routing {
            endpoint.auto_deployed_revision_id = follows;
        }
        function.deploy_latest_revision();
```
and services/service-com-amazonaws-lambdaweb-lambdaweb/src/state.rs:485-494:
```
            let already_deployed =
                endpoint.auto_deployed_revision_id.as_deref() == Some(revision_id.as_str());
            if already_deployed {
                continue;
            }
            endpoint.revision_weights = vec![crate::ops::types::RevisionWeight {
                revision_id: revision_id.clone(),
                weight: FULL_WEIGHT,
            }];
            endpoint.auto_deployed_revision_id = Some(revision_id.clone());
```

The helper this path skips, which the crate already states once — services/service-com-amazonaws-lambdaweb-lambdaweb/src/state/endpoints.rs:647-650:
```
pub fn routing_follows_the_mode(function: &WebFunction, auto_deployment_mode: &str) -> bool {
    auto_deployment_mode == AUTO_DEPLOYMENT_MODE_LATEST_REVISION
        && function.newest_built_revision().is_some()
}
```
and its one caller, services/service-com-amazonaws-lambdaweb-lambdaweb/src/ops/create_web_function_endpoint.rs:411:
```
    if !crate::state::routing_follows_the_mode(function, mode) {
```

Test coverage: tests/all/endpoint_routing_deployability.rs and tests/all/endpoint_auto_deployment_weights.rs exercise the deployability branch and the auto-deployment switch, but no row pairs a connector-pinned OLDER revision in `revisionWeights` with `autoDeploymentMode: LatestRevision` on a `MultiRegion`/`PerRegion` endpoint, so nothing pins this combination.

## Steps to Reproduce

1. PUT /2025-03-07/web-functions with functionName F and a revisionConfig whose serviceConfig sets egressNetworkConnectorArn (revision R1); wait for R1 to report Active
2. POST /2025-03-07/web-functions/F/revisions with a serviceConfig that sets NO egressNetworkConnectorArn (revision R2); wait for R2 to report Active — R2 is now the newest built revision
3. PUT /2025-03-07/web-functions/F/endpoints with endpointName E, endpointType MultiRegion, regions naming a Region other than the home Region, authType IamAuth, autoDeploymentMode Disabled and revisionWeights [{R2,100}] — accepted, because R2 names no connector
4. PATCH /2025-03-07/web-functions/F/endpoints/E with {"revisionWeights":[{"revisionId":"<R1>","weight":100}],"autoDeploymentMode":"LatestRevision"}
5. Observe 400 ValidationException "An endpoint of type MultiRegion can't serve a revision that specifies the network connector ...", although the switch into LatestRevision mode discards the requested weights and would have left the endpoint serving R2 ([{R2,100}]) — the routing the same rule allows
6. Repeat step 4 without "autoDeploymentMode": "LatestRevision" and observe the refusal is correct there, because the named weights ARE the routing the endpoint is left serving
