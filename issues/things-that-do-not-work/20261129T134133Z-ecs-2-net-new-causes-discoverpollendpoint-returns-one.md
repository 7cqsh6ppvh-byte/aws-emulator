Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ecs.discover-poll-endpoint-returns-agent-endpoint ecs.deployment-read-ops-on-missing-cluster-not-found
Issue-Shape-Id: com.amazonaws.ecs#AmazonEC2ContainerServiceV20141113
Issue-Key: ecs.discover-poll-endpoint-returns-agent-endpoint|run#10|AssertionError|assert first["endpoint"] != first["telemetryEndpoint"], "endpoint and telemetryEndpoint must not be identical"
Issue-Key: ecs|DescribeDaemonDeployments|InvalidParameterException
Issue-Commit: 8ce01863317bcd010455012273e5b1cf776046d1

# ecs: 2 net-new causes — DiscoverPollEndpoint returns one address for both endpoint and telemetryEndpoint, and DescribeDaemonDeployments refuses an unresolvable ARN with InvalidParameterException instead of a per-entry failure

> _Note: this issue was identified against the code base at commit `8ce01863317bcd010455012273e5b1cf776046d1`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DiscoverPollEndpoint

## Description
Two net-new root causes under the `ecs` heading (Cause 1 of 2 .. Cause 2 of 2). Neither is marked OWNED/ALREADY FILED in the replay report.

Cause 1 of 2: DiscoverPollEndpoint hands the agent the SAME address in `endpoint` and `telemetryEndpoint`.
Failing check ids: ecs.discover-poll-endpoint-returns-agent-endpoint
AWS: Smithy (com.amazonaws.ecs) DiscoverPollEndpoint -> DiscoverPollEndpointResponse with three independent String members, documented as distinct planes: `endpoint` — "The endpoint for the Amazon ECS agent to poll"; `telemetryEndpoint` — "The telemetry endpoint for the Amazon ECS agent"; `serviceConnectEndpoint` — "The endpoint for the Amazon ECS agent to poll for Service Connect configuration". The recording for a registered container instance shows all of them as `https://` URLs and shows the agent-poll and telemetry values as DIFFERENT addresses, stable across repeated calls for the same container instance. The requirement is therefore: three https base addresses, the agent-poll and telemetry ones not equal to each other, each unchanged on a repeat call for the same instance. (The concrete hostnames are per-deployment values, not part of the requirement.)
Emulator: both members carry one and the same value — the base address this deployment is reached on. Replay: AssertionError "endpoint and telemetryEndpoint must not be identical" at the assert `first["endpoint"] != first["telemetryEndpoint"]`, after both passed the `startswith("https://")` checks. The handler states this deliberately: it announces `agent_announced_endpoint(here)` for BOTH `endpoint` and `telemetry_endpoint`.
Why: an agent (or any client reproducing the agent handshake) that discovers its two channels from this response cannot tell the agent-communication plane from the telemetry plane — it has one address where AWS gives two, so code that keys state, connections or metrics by the discovered endpoint collapses the two channels into one and any fidelity test that distinguishes them fails.
Fix: the DiscoverPollEndpoint handler's response construction (its endpoint-announcement helpers in the service state), which must announce a distinct address per plane for the same deployment instead of one shared base.
Traces: ecs.discover-poll-endpoint-returns-agent-endpoint

Cause 2 of 2: DescribeDaemonDeployments refuses a well-formed daemon-deployment ARN that resolves to nothing with a 400 InvalidParameterException, instead of answering 200 with an empty `daemonDeployments` list and a per-entry `failures` record.
Failing check ids: ecs.deployment-read-ops-on-missing-cluster-not-found
AWS: Smithy (com.amazonaws.ecs) DescribeDaemonDeployments — input `daemonDeploymentArns` (required StringList), output `daemonDeployments` (DaemonDeploymentList) AND `failures` (Failures). The presence of the `failures` member is the modeled per-entry channel for entries that resolve to nothing; the recording shows that an ARN of the right shape whose cluster segment names a cluster that does not exist is answered with HTTP 200, `daemonDeployments: []` and one `failures` entry naming the ARN that was asked about. InvalidParameterException is modeled for this operation, but is reserved for an input that is not a usable identifier at all — not for an identifier that simply resolves to nothing.
Emulator: the call is refused with HTTP 400, error code `InvalidParameterException`, message "Request parameter(s) are invalid." (that whole sentence is the emulator's fixed text; it names neither the member nor the ARN). Replay detail: "An error occurred (InvalidParameterException) when calling the DescribeDaemonDeployments operation: Request parameter(s) are invalid." The refusal comes from the pre-resolution guard in the handler, which treats an entry "naming a DAEMON this account does not hold" as an invalid parameter and returns InvalidParameterException before the per-entry `failures` loop below it ever runs.
Why: a client that describes deployment ARNs it holds (or probes one it is unsure of) gets an exception where AWS gives a 200 it can inspect; the documented contract — resolved rollouts in `daemonDeployments`, unresolvable ones in `failures` — is unreachable, so batch describes of mixed-validity ARNs fail wholesale instead of reporting per-entry failures, and error-handling paths that branch on `failures` never execute.
Fix: the DescribeDaemonDeployments handler's input guard (`daemon_arn_list_refusal` with DaemonArnListRead::DEPLOYMENTS) must stop classifying an unresolvable-but-well-formed ARN as an invalid parameter and let it fall through to the per-entry `failures` channel the handler already builds.
Traces: ecs.deployment-read-ops-on-missing-cluster-not-found

## Evidence
Replay of suite simparity-behavioral-aws-v1 against the booted emulator; service heading `ecs` 485/528 (92%), 43 failed — 41 of them OWNED/ALREADY FILED, the two ids in trace_ids survive.

Cause 1: [mismatch] ecs.discover-poll-endpoint-returns-agent-endpoint
  File "check_ecs_discover_poll_endpoint_returns_agent_endpoint.py", line 38, in run
    assert first["endpoint"] != first["telemetryEndpoint"], "endpoint and telemetryEndpoint must not be identical"
  AssertionError: endpoint and telemetryEndpoint must not be identical
  Sequence: CreateCluster -> RegisterContainerInstance (real signed identity document) -> DiscoverPollEndpoint(cluster, containerInstance) twice.
  Expected: endpoint and telemetryEndpoint are both https URLs and are DIFFERENT addresses, each stable across the repeated call. Actual: one address returned in both members.
  Emulator source consulted: services/service-com-amazonaws-ecs-amazonec2containerservicev20141113/src/ops/discover_poll_endpoint.rs lines 258-279 — `let announced = crate::state::agent_announced_endpoint(here.as_str());` then `endpoint: Some(announced.clone()), telemetry_endpoint: Some(announced)`; the module doc (lines 3-11) records the same intent ("each the base address THIS emulator is reached at").

Cause 2: [mismatch] ecs.deployment-read-ops-on-missing-cluster-not-found
  File "check_ecs_deployment_read_ops_on_missing_cluster_not_found.py", line 298, in run
  AssertionError: daemon deployment/revision ops not exercisable here: An error occurred (InvalidParameterException) when calling the DescribeDaemonDeployments operation: Request parameter(s) are invalid.
  Sequence: create a Managed Instances capacity provider -> RegisterDaemonTaskDefinition -> CreateDaemon -> ListDaemonDeployments (returns the deployment ARN) -> DescribeDaemonDeployments on that ARN with the cluster segment swapped for a cluster that does not exist.
  Expected: HTTP 200, `daemonDeployments: []`, `failures` holding one entry for the ARN asked about (the check asserts `resp["daemonDeployments"] == []` and `resp.get("failures")`). Actual: HTTP 400 InvalidParameterException "Request parameter(s) are invalid."
  Emulator source consulted: services/service-com-amazonaws-ecs-amazonec2containerservicev20141113/src/ops/describe_daemon_deployments.rs lines 185-224 — the `daemon_arn_list_refusal` guard returns InvalidParameterException for an entry naming a daemon the account does not hold, short-circuiting the `failures.push(crate::state::missing_failure(reference))` branch directly below it.

Smithy consulted (model services/service-com-amazonaws-ecs-amazonec2containerservicev20141113/smithy-model/com-amazonaws-ecs-amazonec2containerservicev20141113.json): DiscoverPollEndpoint input {cluster, containerInstance} / output {endpoint, telemetryEndpoint, serviceConnectEndpoint}, errors AccessDeniedException 403, ClientException 400, InvalidParameterException 400, ServerException 500; DescribeDaemonDeployments input {daemonDeploymentArns required} / output {daemonDeployments, failures}, errors AccessDeniedException 403, ClientException 400, ClusterNotFoundException 400, InvalidParameterException 400, ServerException 500, UnsupportedFeatureException 400.

## Steps to Reproduce
1. Clone the repo and replay the behavioral suite; both ids in trace_ids reproduce.
2. Cause 1: ecs.CreateCluster, register a container instance into it, then call ecs.DiscoverPollEndpoint(cluster=<clusterArn>, containerInstance=<ciArn>) twice. Expected two https addresses with endpoint != telemetryEndpoint, identical across the two calls; the emulator returns the same single address in both members.
3. Cause 2: create a Managed Instances capacity provider on a cluster, RegisterDaemonTaskDefinition, CreateDaemon, read a deployment ARN from ListDaemonDeployments, then call ecs.DescribeDaemonDeployments(daemonDeploymentArns=[<that ARN with the cluster segment replaced by a nonexistent cluster name>]). Expected HTTP 200 with daemonDeployments == [] and one failures entry; the emulator answers 400 InvalidParameterException "Request parameter(s) are invalid."
4. Re-replay the two ids in trace_ids to confirm the fix.
