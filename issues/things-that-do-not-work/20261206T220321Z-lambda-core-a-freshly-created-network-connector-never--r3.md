Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: lambda-core.network-connector-create-nonexistent-subnet-rejected
Issue-Shape-Id: com.amazonaws.lambdacore#LambdaCoreApiService
Issue-Key: lambda-core.network-connector-create-nonexistent-subnet-rejected|_poll_until#4|AssertionError|raise AssertionError(f"condition not met within {timeout_s}s (last={last!r})")
Issue-Commit: e24582bdf5eadbb2e17da9b2a6cac93db78f6f7b

# lambda-core: a freshly created network connector never reaches ACTIVE inside a client's poll window — PENDING→ACTIVE is again gated behind a fixed 3-second wall-clock span (regresses a previously fixed issue)

> _Note: this issue was identified against the code base at commit `e24582bdf5eadbb2e17da9b2a6cac93db78f6f7b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetNetworkConnector

## Description
One root cause (Cause 1 of 1).

This behavior regresses the resolved issue 20261202T023443Z-lambda-core-a-freshly-created-network-connector-never--r2.md, which carried this exact check and this exact mechanism; a resolved issue does not cover a failure, so it is filed again. The oscillation matters for the fix: the opposite complaint has also been filed and resolved (20261202T130620Z-lambda-core-the-pending-window-of-a-network.md and 20261124T010834Z / 20261130T082400Z — 'the PENDING window has zero length, so the ResourceConflictException state gates on Update/DeleteNetworkConnector are unreachable'). A fix that only lengthens or only shortens the wall-clock span flips the defect back and forth; both requirements have to hold at once (see Fix).

Cause 1 of 1: CreateNetworkConnector accepts an admissible VPC_EGRESS request, answers 202 with State=PENDING (correct), and arms the PENDING→ACTIVE transition as a due instant 3 seconds of wall clock in the future. GetNetworkConnector only materialises that transition once the wall clock has passed the due instant, so a client that does exactly what the documentation prescribes — create, then poll GetNetworkConnector until ACTIVE — is answered State=PENDING / StateReason="Initial creation" on every read inside a poll window shorter than that span, and the connector never converges to a terminal state. Failing check: lambda-core.network-connector-create-nonexistent-subnet-rejected.

AWS: Smithy model services/service-com-amazonaws-lambdacore-lambdacoreapiservice/smithy-model/com-amazonaws-lambdacore-lambdacoreapiservice.json documents CreateNetworkConnector (POST /2026-04-04/network-connectors, success 202) as asynchronous: "The network connector starts in PENDING state while ENIs are provisioned in your VPC ... Use GetNetworkConnector to poll the connector state until it reaches ACTIVE." GetNetworkConnector (GET /2026-04-04/network-connectors/{Identifier}, 200) reports State from NetworkConnectorState (ACTIVE | DELETE_FAILED | DELETING | FAILED | INACTIVE | PENDING) with a StateReason explaining it. The modeled contract therefore requires CONVERGENCE for a connector built from a subnet, security group and operator role the account holds: ACTIVE on success, or FAILED with a StateReason naming the provisioning failure. Recorded behavior only for the window's LENGTH — no document states a duration; what the model states is the client side of it, namely that the prescribed poll terminates.

Emulator: the create answers 202 State=PENDING, and every GetNetworkConnector issued in the window the replay had available answers HTTP 200 with the transient still in place — State="PENDING", StateReason="Initial creation", Version=1, LatestVersion=1, the echoed VpcEgressConfiguration and OperatorRole. The owed ACTIVE is stored as PendingTransition{ due: settles_at(now), change: State("ACTIVE") } where settles_at(started) = started + ASYNCHRONOUS_WORK_TAKES (a fixed Duration::from_secs(3)), and the settle step applies the change only when now >= due, so the read that immediately follows the create reports PENDING no matter what the client does. In the replay the check's poll for State in (ACTIVE, FAILED) expired with the connector still PENDING ("condition not met within 1.0s").

Why: a client following the documented loop cannot make progress — nothing it can do brings the state forward, so it either spins to its own deadline or proceeds against a connector it believes is still provisioning. Everything gated on the documented ACTIVE precondition (attaching the connector to a MicroVm or WebFunction, UpdateNetworkConnector which requires ACTIVE) is unreachable, and a short-budget poller sees no terminal state at all. Concretely here the check's actual subject was never exercised: CreateNetworkConnector with a well-formed but non-existent subnet must be refused 400 InvalidParameterValueException with the message "Error occurred while DescribeSubnets. EC2 Error Code: InvalidSubnetID.NotFound. EC2 Error Message: The subnet ID '<subnet-id>' does not exist" — fixed text, with the quoted subnet id taken from the request — and must persist no connector; that assertion and the ListNetworkConnectors absence assertion after it are unverified in this run.

Fix: the network-connector state settlement in this service's state — the owed-transition clock that CreateNetworkConnector arms and that GetNetworkConnector / ListNetworkConnectors / ListNetworkConnectorVersions materialise when they report a record. The create's own answer must keep carrying PENDING (it already does) and a call that arrives before the connector has been observed as provisioned must still see PENDING (so the modeled ResourceConflictException gates on Update/DeleteNetworkConnector stay reachable — the requirement the opposite, now-resolved issues recorded), while the FIRST GetNetworkConnector read that follows the create must be able to report the owed ACTIVE. Settle a creation's owed transition on the read that reports it (read-triggered, not wall-clock-triggered) rather than gating it on a fixed multi-second span, so both requirements hold for any poll interval and any client budget.

Traces: lambda-core.network-connector-create-nonexistent-subnet-rejected (mismatch — the positive-control poll for ACTIVE/FAILED expired with the connector PENDING, before the subnet-rejection assertions ran). Code citations: services/service-com-amazonaws-lambdacore-lambdacoreapiservice/src/ops/create_network_connector.rs lines 347-354 (PendingTransition due = settles_at(now), change = State(ACTIVE)); src/state.rs lines 188-191 (settles_at) and line 216 (ASYNCHRONOUS_WORK_TAKES = Duration::from_secs(3)); src/state.rs lines 599-613 (settle_all applies a change only once now >= due).

## Evidence
Expected (AWS, per the modeled async contract): CreateNetworkConnector -> HTTP 202 State="PENDING"; polling GetNetworkConnector then converges -> HTTP 200 State="ACTIVE" (or State="FAILED" with a StateReason naming the provisioning failure), so the documented poll loop terminates and the connector becomes usable.

Actual (emulator): GetNetworkConnector answers HTTP 200 with the transient unchanged for a fixed 3 s of wall clock, e.g.
  {'Arn': 'arn:aws:lambda:<region>:<account>:network-connector:<id>', 'Name': '<name>-ctl0', 'Id': '<id>', 'Version': 1, 'LatestVersionArn': '<arn>:1', 'LatestVersion': 1, 'Configuration': {'VpcEgressConfiguration': {'SubnetIds': ['<subnet-id>'], 'SecurityGroupIds': ['<sg-id>'], 'NetworkProtocol': 'IPv4', 'AssociatedComputeResourceTypes': ['MicroVm']}}, 'OperatorRole': 'arn:aws:iam::<account>:role/<role>', 'State': 'PENDING', 'StateReason': 'Initial creation', 'LastModified': <timestamp>}
(ids, names, account, region, port and timestamp are per-run values and are not requirements; the requirement is that State/StateReason converge on the first read after the create.)

Replay failure: AssertionError: condition not met within 1.0s (last={... 'State': 'PENDING', 'StateReason': 'Initial creation' ...}), raised from the check's _poll_until over lambda-core:GetNetworkConnector waiting for State in ("ACTIVE", "FAILED"). The poll performs its first probe immediately after the 202, so a transition materialised by that first read would have converged.

Mechanism in the checkout: create_network_connector.rs arms PendingTransition{ due: settles_at(now), change: State("ACTIVE") }; state.rs defines settles_at(started) = started + ASYNCHRONOUS_WORK_TAKES with ASYNCHRONOUS_WORK_TAKES = Duration::from_secs(3); settle/settle_all apply the change only when now >= pending.due. state.rs's own design note asserts the loop converges "however small the budget it gives the loop" — the served behavior contradicts that note.

Side effect: because the positive control never reached ACTIVE, this check's primary assertions (the non-existent-subnet refusal message above, and that ListNetworkConnectors shows no connector for the rejected name) were never reached and remain unverified.

## Steps to Reproduce
1. Against the emulator create an EC2 VPC, a subnet in an available AZ and a security group in that VPC, plus an IAM role trusting lambda.amazonaws.com with AWSLambdaNetworkConnectorOperatorPolicy attached.
2. lambda-core CreateNetworkConnector(Name=<unique>, Configuration={VpcEgressConfiguration:{SubnetIds:[<subnet-id>], SecurityGroupIds:[<sg-id>], NetworkProtocol:'IPv4', AssociatedComputeResourceTypes:['MicroVm']}}, OperatorRole=<role-arn>) -> HTTP 202, State='PENDING'.
3. Immediately call lambda-core GetNetworkConnector(Identifier=<Id from step 2>) -> HTTP 200, State='PENDING', StateReason='Initial creation'.
4. Poll GetNetworkConnector inside a window shorter than 3 seconds (a client with one immediate probe): the state never becomes 'ACTIVE' or 'FAILED', so the documented poll loop never terminates.
5. Replay lambda-core.network-connector-create-nonexistent-subnet-rejected: it fails in _active_control with "condition not met within 1.0s (last={... 'State': 'PENDING' ...})" before its subnet-rejection assertions run.
6. Also re-check the opposite requirement after any fix: immediately after the create (before the connector has been reported ACTIVE), UpdateNetworkConnector and DeleteNetworkConnector must still see a PENDING connector and answer the modeled ResourceConflictException gates.
