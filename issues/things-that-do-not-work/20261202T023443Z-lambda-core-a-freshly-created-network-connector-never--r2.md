Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: lambda-core.network-connector-create-nonexistent-subnet-rejected
Issue-Shape-Id: com.amazonaws.lambdacore#LambdaCoreApiService
Issue-Key: lambda-core.network-connector-create-nonexistent-subnet-rejected|_poll_until#4|AssertionError|raise AssertionError(f"condition not met within {timeout_s}s (last={last!r})")
Issue-Commit: 28debefc4cd60be4c2c9af41c3ca1bfed29a67ad

# lambda-core: a freshly created network connector never reaches ACTIVE within the poll window — GetNetworkConnector keeps reporting PENDING because the transition is gated behind a 3-second wall-clock delay

> _Note: this issue was identified against the code base at commit `28debefc4cd60be4c2c9af41c3ca1bfed29a67ad`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetNetworkConnector

## Description
One root cause (Cause 1 of 1).

Cause 1 of 1: CreateNetworkConnector accepts a valid VPC-egress request and answers 202 with State=PENDING (correct), but the connector's PENDING -> ACTIVE transition is owed only after a wall-clock span the emulator invented, so the first GetNetworkConnector a client issues after the create still answers State=PENDING / StateReason="Initial creation", and a client that follows the documented poll loop inside the window the harness allows never observes a terminal state at all. Failing check: lambda-core.network-connector-create-nonexistent-subnet-rejected.

AWS: Smithy (services/service-com-amazonaws-lambdacore-lambdacoreapiservice/smithy-model/com-amazonaws-lambdacore-lambdacoreapiservice.json) documents CreateNetworkConnector as asynchronous: "The network connector starts in PENDING state while ENIs are provisioned in your VPC ... Use GetNetworkConnector to poll the connector state until it reaches ACTIVE." GetNetworkConnector returns HTTP 200 with State in NetworkConnectorState (ACTIVE | DELETE_FAILED | DELETING | FAILED | INACTIVE | PENDING) and a StateReason that explains it. The modeled contract therefore requires that a connector created from a subnet, security group and operator role the account does hold CONVERGES to a terminal state — ACTIVE on success, FAILED with a StateReason on provisioning failure. Recorded behavior only for the length of the provisioning window: no document states a duration, and the recording shows the connector reaching ACTIVE so that the documented poll loop terminates.

Emulator: the create returns 202 with State=PENDING, and every GetNetworkConnector issued in the window the replay had available answers HTTP 200 with State="PENDING", StateReason="Initial creation", Version=1, LatestVersion=1, the echoed VpcEgressConfiguration and the OperatorRole. The connector's ACTIVE transition is recorded as a due instant set to now + a fixed span rather than being materialised by the first read that reports the record, so the state a poller sees immediately after the create is still the transient. Consequence in the replay: the check's poll for State in (ACTIVE, FAILED) expired with the connector still PENDING ("condition not met within 1.0s"), and because the positive control never went ACTIVE the check's actual subject — that CreateNetworkConnector refuses a non-existent subnet with InvalidParameterValueException and the message "Error occurred while DescribeSubnets. EC2 Error Code: InvalidSubnetID.NotFound. EC2 Error Message: The subnet ID '<subnet-id>' does not exist" (fixed text; the quoted subnet id is the value from the request) and persists no connector — was never exercised at all.

Why: a client that does what the API documentation prescribes — create, then poll GetNetworkConnector until ACTIVE — cannot make progress: nothing it can do brings the state forward, so it either spins to its own deadline or proceeds against a connector it believes is still provisioning. Any caller that gates attaching the connector to a MicroVm or WebFunction on ACTIVE (the documented precondition) blocks, and every downstream assertion about the connector's steady state is unreachable. The emulator's own design note states the intent that "the poll the documentation prescribes reports ACTIVE on its first look"; the behavior served contradicts it.

Fix: the network-connector state settlement in this service's state — the owed-transition/clock code that CreateNetworkConnector arms and that GetNetworkConnector, ListNetworkConnectors and ListNetworkConnectorVersions materialise when they report a record. The create's own answer must carry PENDING (it already does), while the next read of that record must be able to report the owed ACTIVE: either materialise a creation's owed transition on the first read that follows it, or make the provisioning span short enough that it cannot outlive a single poll interval, instead of a fixed multi-second wall-clock gate.

Traces: lambda-core.network-connector-create-nonexistent-subnet-rejected (mismatch — poll for ACTIVE/FAILED expired with the connector PENDING). Code citations: services/service-com-amazonaws-lambdacore-lambdacoreapiservice/src/ops/create_network_connector.rs lines 347-354 (PendingTransition due = settles_at(now), change = State(ACTIVE)); src/state.rs lines 188-200 (settles_at / ASYNCHRONOUS_WORK_TAKES); src/state.rs lines 265-271 and 325-331 (settle applies the change only once now >= due); src/ops/get_network_connector.rs lines 235-246 and 274 (settled_mut then reports connector.state).

Not covered by an open issue: 20261201T120815Z-lambda-core-createnetworkconnector-accepts-an-operatorrole-it-cannot.md concerns CreateNetworkConnector admitting an unusable OperatorRole, and 20261023T022015Z-lambda-core-admits-requests-aws-refuses-and-misclassifies.md concerns identifier refusal classification; neither covers a connector that never leaves PENDING.

## Evidence
Expected (AWS, per the modeled async contract): after CreateNetworkConnector (HTTP 202, State=PENDING) with a subnet, security group and operator role the account holds, polling GetNetworkConnector converges — HTTP 200 with State="ACTIVE" (or State="FAILED" with a StateReason naming the provisioning failure). Only then is the connector usable and the poll loop the documentation prescribes terminates.

Actual (emulator): every GetNetworkConnector in the available window answers HTTP 200 with the transient still in place:
  {'Arn': 'arn:aws:lambda:<region>:<account>:network-connector:<id>', 'Name': '<name>-ctl0', 'Id': '<id>', 'Version': 1, 'LatestVersionArn': '<arn>:1', 'LatestVersion': 1, 'Configuration': {'VpcEgressConfiguration': {'SubnetIds': ['<subnet-id>'], 'SecurityGroupIds': ['<sg-id>'], 'NetworkProtocol': 'IPv4', 'AssociatedComputeResourceTypes': ['MicroVm']}}, 'OperatorRole': 'arn:aws:iam::<account>:role/<role>', 'State': 'PENDING', 'StateReason': 'Initial creation', 'LastModified': <timestamp>}
(ids, names, account, region and timestamp above are per-run values, not requirements; the requirement is State/StateReason convergence.)

Replay failure: AssertionError: condition not met within 1.0s (last={... 'State': 'PENDING', 'StateReason': 'Initial creation' ...}) raised from the check's _poll_until over `lambda-core:GetNetworkConnector` waiting for State in ("ACTIVE", "FAILED").

Mechanism in the checkout: create_network_connector.rs arms PendingTransition{ due: settles_at(now), change: State("ACTIVE") } where settles_at(started) = started + ASYNCHRONOUS_WORK_TAKES (Duration::from_secs(3), state.rs), and NetworkConnector::settle / ConnectorVersion::settle apply the change only when now >= pending.due — so the read that immediately follows the create reports PENDING.

Side effect: because the positive control never reached ACTIVE, the check's primary assertions (CreateNetworkConnector on a non-existent subnet must answer InvalidParameterValueException with "Error occurred while DescribeSubnets. EC2 Error Code: InvalidSubnetID.NotFound. EC2 Error Message: The subnet ID '<subnet-id>' does not exist", and ListNetworkConnectors must show no connector for the rejected name) were never reached, so this operation's rejection path is unverified in this run.

## Steps to Reproduce
1. Against the emulator, create an EC2 VPC, a subnet in an available AZ and a security group in that VPC, and an IAM role trusting lambda.amazonaws.com with AWSLambdaNetworkConnectorOperatorPolicy attached.
2. lambda-core CreateNetworkConnector(Name=<unique>, Configuration={VpcEgressConfiguration:{SubnetIds:[<subnet-id>], SecurityGroupIds:[<sg-id>], NetworkProtocol:'IPv4', AssociatedComputeResourceTypes:['MicroVm']}}, OperatorRole=<role-arn>) -> HTTP 202, State='PENDING'.
3. Immediately call lambda-core GetNetworkConnector(Identifier=<Id from step 2>) -> HTTP 200, State='PENDING', StateReason='Initial creation'.
4. Keep polling GetNetworkConnector within one short poll window (a single immediate look, as a client whose budget allows one probe does): the state never becomes 'ACTIVE' or 'FAILED' — the connector does not converge, where real AWS's documented poll loop terminates in ACTIVE.
5. Replay the behavioral check lambda-core.network-connector-create-nonexistent-subnet-rejected: it fails in _active_control with "condition not met within 1.0s (last={... 'State': 'PENDING' ...})" before its subnet-rejection assertions run.
