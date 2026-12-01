Issue-Source: trace-sweep-divergence
Issue-Trace: ecs-daemon-and-express-gateway-error-paths
Issue-Step: task#5
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: ecs-daemon-and-express-gateway-error-paths ecs-gateway-cluster-association-and-route-listing
Issue-Shape-Id: com.amazonaws.ecs#AmazonEC2ContainerServiceV20141113
Issue-Key: ecs|DescribeDaemonDeployments|4xx->2xx|$.__type
Issue-Key: ecs|DescribeDaemonDeployments|4xx->2xx|$.message
Issue-Key: ecs|DescribeDaemonDeployments|4xx->2xx|status
Issue-Key: ecs|ListGateways|2xx->2xx|$
Issue-Key: ecs|ListGateways|2xx->2xx|$.gateways
Issue-Commit: 05a97803afd4949feb84d976e2dc33f06f4c4f1d

# ECS daemon-deployment validation and gateway deletion are not applied (2 causes)

> _Note: this issue was identified against the code base at commit `05a97803afd4949feb84d976e2dc33f06f4c4f1d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeDaemonDeployments

## Description
Two net-new root causes on the newer ECS surfaces: DescribeDaemonDeployments no longer refuses an input that identifies nothing at all, and a deleted gateway is never removed from the store so ListGateways keeps serving it. Each is a separate work item; both must be closed before submitting.

Cause 1 of 2: DescribeDaemonDeployments answers 200 for a request whose daemonDeploymentArns entry is not a usable identifier, instead of refusing it 400 InvalidParameterException (fixture ecs-daemon-and-express-gateway-error-paths, step task#5).
AWS: Smithy (com.amazonaws.ecs) DescribeDaemonDeployments takes daemonDeploymentArns (@required StringList) and returns BOTH daemonDeployments (DaemonDeploymentList) and failures (Failures); its modeled client errors include InvalidParameterException (httpError 400, defaulted) and ClientException (400). The two channels are for two different conditions: an identifier of the right shape that simply RESOLVES to nothing is answered 200 with an empty daemonDeployments and a per-entry failures record, while an entry that identifies no rollout of any account — i.e. is not a usable daemon-deployment identifier at all — is refused for what it IS. The recorded refusal for this step is HTTP 400, __type 'InvalidParameterException', message 'Request parameter(s) are invalid.' — the whole sentence is fixed text, with no part taken from the request or from state.
Emulator: answers HTTP 200 with no __type and no message (the input guard no longer fires for this entry).
Why: a request the service rejects is reported as a success, so a caller that sent a malformed or wrong-type ARN gets an empty/partial answer and concludes the rollout does not exist instead of fixing its request — and every negative test of this operation's input contract passes wrongly. The 200 is indistinguishable from "the deployment is gone", which drives cleanup/recreate logic.
Fix: the DescribeDaemonDeployments handler's pre-resolution input guard (crate::state::DaemonArnListRead::DEPLOYMENTS.refusal, invoked at services/service-com-amazonaws-ecs-amazonec2containerservicev20141113/src/ops/describe_daemon_deployments.rs lines 191-202) must still classify an entry that is not a usable daemon-deployment identifier as an invalid parameter and refuse with InvalidParameterException 'Request parameter(s) are invalid.', while continuing to let a well-formed-but-unresolvable entry fall through to the per-entry failures channel below it.
Note: the RESOLVED issue 20261129T134133Z-ecs-2-net-new-causes-discoverpollendpoint-returns-one.md required exactly that fall-through for a well-formed ARN naming a nonexistent cluster; this divergence looks like that relaxation applied too widely, and a resolved issue covers no failure, so it is filed here.
Traces: ecs-daemon-and-express-gateway-error-paths#task#5.

Cause 2 of 2: a deleted gateway is still returned by ListGateways, with status ACTIVE (fixture ecs-gateway-cluster-association-and-route-listing, step teardown#13).
AWS: Smithy DeleteGateway is documented "Deletes a gateway... DeleteGateway is a synchronous operation. After you delete a gateway, subsequent requests for it return a GatewayNotFoundException", and it returns the gateway's status, "After a successful delete, the status is DELETED" (GatewayStatus enum: ACTIVE, UPDATE_IN_PROGRESS, UPDATE_COMPLETE, UPDATE_FAILED, DELETED). ListGateways (output gateways -> GatewaySummaryList, with an optional status filter) therefore stops reporting a deleted gateway: the recorded teardown poll converges on gateways: [].
Emulator: ListGateways keeps returning the gateway — one GatewaySummary with status 'ACTIVE' — for 7 poll attempts until the poll is cut at its 60 s cap. The gateway is never removed because DeleteGateway is still an unimplemented scaffold in this checkout: services/service-com-amazonaws-ecs-amazonec2containerservicev20141113/src/ops/delete_gateway.rs line 177 returns crate::scaffolded::Scaffolded::not_implemented("DeleteGateway") (HTTP 501), so nothing ever mutates the gateway store.
Why: a caller cannot delete a gateway at all — teardown leaks it, a provisioning tool's stack delete never completes, and any client that waits for the deleted gateway to disappear (or for status DELETED) waits forever. Worse, the leaked gateway keeps its name, so a later create of the same name collides with a resource AWS would have removed.
Fix: implement the DeleteGateway handler (delete_gateway.rs is the only file for that operation) so it enforces the documented preconditions (deletion protection disabled, no ACTIVE/DISASSOCIATING cluster associations), removes/marks the gateway in the gateway state, returns gatewayArn/name/status DELETED, and makes subsequent reads answer GatewayNotFoundException — after which ListGateways stops reporting it.
Related but NOT covering: open issue 20261126T145134Z-ecs-gateway-reads-diverge-created-and-updated-gateway.md covers CreateGateway/UpdateGateway state and the DescribeGateway not-found class, and carries neither this replay key nor DeleteGateway; open issue 20261129T134133Z-ecs-associategatewaywithcluster-stub.md covers only the AssociateGatewayWithCluster stub.
Traces: ecs-gateway-cluster-association-and-route-listing#teardown#13.

## Evidence
Replay of trace set simparity-wire-aws-v1 against the booted emulator (emulator_up=true, 1661 steps, 1544 passed, 117 mismatched, score 93%). Both clusters are reported with stub_path empty and owned_by empty.

Cause 1 — fixture ecs-daemon-and-express-gateway-error-paths, step task#5, DescribeDaemonDeployments:
  status: expected 400, got 200
  $.__type: expected 'InvalidParameterException', got absent
  $.message: expected 'Request parameter(s) are invalid.', got absent
  (message is wholly fixed text — it names neither a member nor an ARN — so this is not a per-run value difference)

Cause 2 — fixture ecs-gateway-cluster-association-and-route-listing, step teardown#13, ListGateways, 200 vs 200:
  $.gateways: poll: 1 item(s), not 0 after 7 attempt(s); $: poll capped at 60 s
  served body: {'gateways': [{'gatewayArn': 'arn:aws:ecs:<region>:<account>:gateway/<name>', 'name': '<name>', 'status': 'ACTIVE', 'createdAt': <ts>}]} where the recording has an empty gateways list. (The ARN, name and timestamp are per-run values; the requirement is that the deleted gateway is no longer listed.)
  Emulator source consulted: services/service-com-amazonaws-ecs-amazonec2containerservicev20141113/src/ops/delete_gateway.rs lines 3-12 and 177 — the module still carries the 'SCAFFOLDED, NOT IMPLEMENTED' marker and handle() returns not_implemented("DeleteGateway").

Smithy consulted (services/service-com-amazonaws-ecs-amazonec2containerservicev20141113/smithy-model/com-amazonaws-ecs-amazonec2containerservicev20141113.json): DescribeDaemonDeployments input {daemonDeploymentArns required} / output {daemonDeployments, failures}, errors AccessDeniedException 403, ClientException 400, ClusterNotFoundException 400, InvalidParameterException 400, ServerException 500, UnsupportedFeatureException 400; DeleteGateway input {gateway required} / output {gatewayArn, name, status: GatewayStatus}, errors incl. GatewayNotFoundException 400; GatewayStatus = [ACTIVE, UPDATE_IN_PROGRESS, UPDATE_COMPLETE, UPDATE_FAILED, DELETED]; ListGateways output {gateways: GatewaySummaryList, nextToken}.

## Steps to Reproduce
1. git_clone, then replay_wire_corpus (trace set simparity-wire-aws-v1).
2. Cause 1 — ecs-daemon-and-express-gateway-error-paths#task#5: call DescribeDaemonDeployments with the fixture's daemonDeploymentArns entry (one that is not a usable daemon-deployment identifier). Expect HTTP 400, __type 'InvalidParameterException', message 'Request parameter(s) are invalid.'; the emulator answers 200 with neither member.
3. Cause 2 — ecs-gateway-cluster-association-and-route-listing: run the fixture through teardown#13. After the teardown deletes the gateway, poll ListGateways. Expect gateways: [] (and DeleteGateway itself to answer 200 with status DELETED); the emulator keeps returning the gateway with status 'ACTIVE' until the poll is cut at 60 s, because DeleteGateway answers 501 NotImplemented.
4. Re-replay both fixture/step pairs (Issue-Trace / Issue-Trace-Ids) to confirm the fix.
