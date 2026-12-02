Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: lambda-core.network-connector-update-pending-conflict-then-active-success lambda-core.pending-connector-rejects-update-and-delete
Issue-Shape-Id: com.amazonaws.lambdacore#LambdaCoreApiService
Issue-Key: lambda-core.network-connector-update-pending-conflict-then-active-success|_error#8|AssertionError|raise AssertionError("the call unexpectedly SUCCEEDED; real AWS rejects it")
Issue-Key: lambda-core.pending-connector-rejects-update-and-delete|run#11|AssertionError|assert proven, (
Issue-Commit: 7e92ff616e3b3d3248cea4d4a62006ee9cb514f2

# lambda-core: the PENDING window of a network connector collapses in ~15 ms, so the ResourceConflictException state gates on UpdateNetworkConnector and DeleteNetworkConnector are unreachable

> _Note: this issue was identified against the code base at commit `7e92ff616e3b3d3248cea4d4a62006ee9cb514f2`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
UpdateNetworkConnector

## Description
Cause 1 of 1: a freshly created network connector leaves PENDING almost immediately, so no mutation a client can issue ever meets a PENDING connector and the state-conflict refusals both operations model are never produced.

AWS: Smithy (com.amazonaws.lambdacore) models NetworkConnectorState with PENDING ("Being created, resources provisioning") and ACTIVE, and CreateNetworkConnector returns State=PENDING and documents polling GetNetworkConnector until the state reaches ACTIVE. UpdateNetworkConnector documents "The connector must be in ACTIVE state to accept updates" and models ResourceConflictException (httpError 409) precisely for it: "The request could not be completed due to a conflict with the current state of the resource. For example, attempting to update a connector that is not in ACTIVE state." DeleteNetworkConnector likewise models ResourceConflictException (409) and is documented for connectors in ACTIVE or FAILED states. Recorded behavior for the duration: a connector sits in PENDING for a provisioning window that spans many client calls (the recordings these checks were taken from observed roughly 250 s), and for that entire window both mutations are refused 409 ResourceConflictException. Update refusal message: fixed text "Network connector ", then the connector Id the service assigned (state-derived value), then " is in state Pending and cannot be updated. Only ACTIVE connectors can be updated." Delete refusal message: entirely fixed text "Network connector is in PENDING state and cannot be deleted". Neither refusal mutates the resource: the connector keeps its persisted Configuration and its State.

Emulator: the lifecycle clock makes the PENDING-to-ACTIVE transition fall due 15 ms after the create (state.rs: ASYNCHRONOUS_WORK_TAKES = Duration::from_millis(15), applied by settles_at and materialised by settled_mut on the next read). CreateNetworkConnector does answer State=PENDING, but the very next client call materialises ACTIVE, so UpdateNetworkConnector issued immediately after the create is ACCEPTED (HTTP 202, a new version appended, LastUpdateStatus=InProgress) instead of refused 409 ResourceConflictException, and GetNetworkConnector right after the mutation already reports a non-PENDING state. The two handlers' gates themselves are present and correct (ops/update_network_connector.rs refuses when connector.state != STATE_ACTIVE via state::update_requires_active; ops/delete_network_connector.rs refuses a state outside {ACTIVE, FAILED, DELETING} via state::delete_refused_in_state, and both message templates match AWS's wording) — they are simply dead code, because no request can arrive inside a 15 ms window.

Why: a client that models the documented lifecycle gets the opposite answer from the emulator. Code that creates a connector and immediately mutates it is told the mutation succeeded, where AWS refuses it 409 and requires the client to poll to ACTIVE first — so a provisioning workflow that works against the emulator fails against AWS. Conversely, a client with retry logic keyed on ResourceConflictException (the standard "wait for ACTIVE then retry" loop) is never exercised, and negative tests asserting that a PENDING connector refuses Update and Delete pass against a service that never refuses anything. The emulator also reports a version appended and LastUpdateStatus progressing for an update AWS would not have accepted, so subsequent version/state assertions diverge from real AWS.

Fix: the connector lifecycle clock in the service state (the PENDING window produced by state::settles_at / state::ASYNCHRONOUS_WORK_TAKES and applied by Store::settled_mut), not the two operation handlers. The PENDING state must persist across subsequent client requests so that a mutation issued after the create still observes it and reaches the existing gates; a window shorter than one client round-trip makes every behavior AWS states over PENDING unobservable.

Traces: behavioral checks lambda-core.network-connector-update-pending-conflict-then-active-success (Update accepted while PENDING) and lambda-core.pending-connector-rejects-update-and-delete (five consecutive creates, none of which stayed PENDING across the Update and the Delete).

## Evidence
Check lambda-core.network-connector-update-pending-conflict-then-active-success: CreateNetworkConnector returned State='PENDING'; the immediately following UpdateNetworkConnector(Identifier=<connector id>, Configuration=<two security groups>) was expected to raise ResourceConflictException with message 'Network connector <id> is in state Pending and cannot be updated. Only ACTIVE connectors can be updated.' Instead the call returned success — AssertionError: 'the call unexpectedly SUCCEEDED; real AWS rejects it' (expected HTTP 409 / ResourceConflictException, got the operation's 202 success).

Check lambda-core.pending-connector-rejects-update-and-delete: the check creates a connector (State='PENDING'), issues UpdateNetworkConnector, then GetNetworkConnector to confirm the mutation hit a PENDING connector, and repeats with a fresh connector up to five times. Every attempt found the connector already out of PENDING after the mutation, so neither the 409 'Network connector <id> is in state Pending and cannot be updated. Only ACTIVE connectors can be updated.' nor the 409 'Network connector is in PENDING state and cannot be deleted' could ever be observed — AssertionError: 'no connector stayed PENDING through both the Update and the Delete, so neither refusal could be observed against a PENDING connector'.

Source of the collapse: services/service-com-amazonaws-lambdacore-lambdacoreapiservice/src/state.rs line 211, ASYNCHRONOUS_WORK_TAKES = Duration::from_millis(15), used by settles_at (line 188) and materialised by settled_mut; the (correct but unreachable) gates are at ops/update_network_connector.rs lines 308-313 and 423-428, and ops/delete_network_connector.rs lines 295-305.

No open issue carries these checks: 20261023T022015Z-lambda-core-admits-requests-aws-refuses-and-misclassifies covers ClientToken ordering, EC2-reference validation and identifier/cross-account classification, and 20261201T120815Z-lambda-core-createnetworkconnector-accepts-an-operatorrole-it-cannot covers OperatorRole validation on create — none of them concerns the PENDING lifecycle window or the state gates on Update/Delete.

## Steps to Reproduce
1. Build and boot the emulator, then point a lambda-core client at it.
2. Create the prerequisites (a VPC with a subnet and a security group via ec2, an operator role via iam).
3. Call CreateNetworkConnector(Name=<name>, Configuration={VpcEgressConfiguration:{SubnetIds:[<subnet>], SecurityGroupIds:[<sg>], NetworkProtocol:'IPv4', AssociatedComputeResourceTypes:['MicroVm']}}, OperatorRole=<role arn>) and observe State='PENDING' in the response.
4. Immediately call UpdateNetworkConnector(Identifier=<Id from step 3>, Configuration=<the same VpcEgressConfiguration with a second security group>). Expected: HTTP 409 ResourceConflictException, message 'Network connector <Id> is in state Pending and cannot be updated. Only ACTIVE connectors can be updated.' Observed: HTTP 202 success with a new version and LastUpdateStatus='InProgress'.
5. Immediately call DeleteNetworkConnector(Identifier=<Id>). Expected while PENDING: HTTP 409 ResourceConflictException, message 'Network connector is in PENDING state and cannot be deleted'. Observed: the delete is accepted, because GetNetworkConnector already reports a non-PENDING state.
6. Call GetNetworkConnector(Identifier=<Id>) directly after step 3 — the state has already advanced past PENDING, i.e. the PENDING window is shorter than one client round-trip.
7. Replay the suite checks lambda-core.network-connector-update-pending-conflict-then-active-success and lambda-core.pending-connector-rejects-update-and-delete to confirm.
