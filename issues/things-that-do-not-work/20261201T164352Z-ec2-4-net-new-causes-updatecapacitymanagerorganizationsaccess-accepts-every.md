Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ec2.op-contract-update-capacity-manager-organizations-access ec2.capacity-manager-organizations-access-toggle-scopes-metric-data ec2.ipam-discovered-accounts-max-results-below-minimum-rejected ec2.op-contract-unassign-private-ip-addresses ec2.dpeer-bidirectional-traffic-needs-the-peer-route-on-both-sides
Issue-Shape-Id: com.amazonaws.ec2#AmazonEC2
Issue-Key: ec2.op-contract-update-capacity-manager-organizations-access|_error#9|AssertionError|raise AssertionError(
Issue-Key: ec2.capacity-manager-organizations-access-toggle-scopes-metric-data|run#8|AssertionError|raise AssertionError(
Issue-Key: ec2.ipam-discovered-accounts-max-results-below-minimum-rejected|_error#4|AssertionError|raise AssertionError(f"real AWS rejects this call, but it SUCCEEDED and returned {result!r}")
Issue-Key: ec2.op-contract-unassign-private-ip-addresses|run#23|AssertionError|assert message == (
Issue-Key: ec2.dpeer-bidirectional-traffic-needs-the-peer-route-on-both-sides|<lambda>#5|Timeout|sent = _call_with_retry(lambda: ssm.send_command(
Issue-Commit: 1712ffcdfcc152e3d068b5c7770be0f07bbb0cde

# ec2: 4 net-new causes — UpdateCapacityManagerOrganizationsAccess accepts every toggle, GetIpamDiscoveredAccounts accepts MaxResults below 100, the UnassignPrivateIpAddresses primary-IP refusal is re-worded, and peered-VPC bidirectional traffic is never observable

> _Note: this issue was identified against the code base at commit `1712ffcdfcc152e3d068b5c7770be0f07bbb0cde`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
UpdateCapacityManagerOrganizationsAccess

## Description
Four net-new root causes in the ec2 emulator, filed from five failing behavioral checks. All four must be closed before submitting.

Cause 1 of 4: UpdateCapacityManagerOrganizationsAccess applies the toggle unconditionally — it honours neither the DryRun short-circuit nor the Organizations entitlement gate, and it accepts turning access OFF when it was never ON. Failing checks: ec2.op-contract-update-capacity-manager-organizations-access, ec2.capacity-manager-organizations-access-toggle-scopes-metric-data.
AWS: Smithy (com.amazonaws.ec2#AmazonEC2): UpdateCapacityManagerOrganizationsAccess takes OrganizationsAccess (required boolean), DryRun (boolean) and ClientToken, and returns UpdateCapacityManagerOrganizationsAccessResult{CapacityManagerStatus, OrganizationsAccess}; the operation declares no modelled errors, so its refusals are the EC2 query common errors. Recorded behavior: with DryRun=true the call never mutates and is refused with Code "DryRunOperation" and the fixed message "Request would have succeeded, but DryRun flag is set." (no variable parts). From an account that is not an AWS Organizations management or delegated-administrator account, OrganizationsAccess=true is refused with Code "CapacityManager.OrganizationTrustedAccessDisabled" and the fixed message "This account can't access Capacity Manager with AWS Organizations. Enable trusted access or use account mode." (no variable parts). With Capacity Manager enabled via EnableCapacityManager(OrganizationsAccess=false), OrganizationsAccess=false is refused with Code "InvalidParameterValue" and the fixed message "Capacity Manager doesn't have organizations access enabled." (no variable parts). In every case GetCapacityManagerAttributes().OrganizationsAccess stays false.
Emulator: all three calls succeed with HTTP 200. The DryRun=true call returns a normal result instead of refusing, and the plain OrganizationsAccess=true call returns 200 with body {CapacityManagerStatus: "enabled", OrganizationsAccess: true} — the flag is actually flipped on an account with no Organizations trusted access. No refusal, no error code, no message.
Why: a client that probes a privileged account-singleton with DryRun gets "you may do this" for something it may not, and one that reads GetCapacityManagerAttributes back believes organization-wide Capacity Manager scope is active. Downstream reads (GetCapacityManagerMetricData grouped by account-id) are then expected to span the organization while only the caller's own account exists, and code that branches on CapacityManager.OrganizationTrustedAccessDisabled to tell the user to enable trusted access never runs.
Fix: the UpdateCapacityManagerOrganizationsAccess handler and its validation — evaluate DryRun ahead of everything else, gate OrganizationsAccess=true on the account being an Organizations management/delegated-administrator account, reject OrganizationsAccess=false when organizations access is not currently enabled, and leave the stored flag untouched on every refusal.

Cause 2 of 4: GetIpamDiscoveredAccounts accepts a MaxResults below the service minimum of 100 instead of refusing it. Failing check: ec2.ipam-discovered-accounts-max-results-below-minimum-rejected.
AWS: Smithy (com.amazonaws.ec2#AmazonEC2): GetIpamDiscoveredAccounts.MaxResults targets IpamMaxResults with range min 1 / max 1000 (the model's envelope), and the operation declares no modelled errors. Recorded behavior: the service enforces a tighter floor than the model — a request carrying MaxResults=1 (sent with client-side parameter validation off) is refused with Code "InvalidMaxResults" and the message "The number of requested max results must be between 100 and 1000."; its text is fixed and the two numbers are the operation's own limits (100 and 1000), not values from the request. MaxResults=100 is accepted and returns IpamDiscoveredAccounts.
Emulator: the MaxResults=1 request answers HTTP 200 with IpamDiscoveredAccounts populated (one entry for the caller account and the discovery region) — no InvalidMaxResults, no message.
Why: the emulator is over-permissive on a documented pagination bound, so a client that passes a small page size is never told its request is invalid; code written against the emulator then fails only against real AWS, and a paginator tuned to a sub-100 page size silently behaves differently on each side.
Fix: GetIpamDiscoveredAccounts' input validation — enforce the 100..1000 MaxResults bound and emit the InvalidMaxResults refusal with the message above before any state is read.

Cause 3 of 4: the UnassignPrivateIpAddresses refusal for the primary private IP carries the wrong message text — it names the interface instead of the rejected address and drops AWS's parameter-value prefix. Failing check: ec2.op-contract-unassign-private-ip-addresses.
AWS: Smithy (com.amazonaws.ec2#AmazonEC2): UnassignPrivateIpAddresses takes NetworkInterfaceId (required) and PrivateIpAddresses, returns Unit, and declares no modelled errors. Recorded behavior: unassigning the ENI's primary private IP is refused with Code "InvalidParameterValue" and the message template "Value (<private-ip>) for parameter privateIpAddress is invalid. The primary IP address of an interface cannot be unassigned." — the fixed text is "Value (" … ") for parameter privateIpAddress is invalid. The primary IP address of an interface cannot be unassigned." and the only variable part is the private IP address taken from the request's PrivateIpAddresses member. A secondary address is removed successfully, and the refused call leaves the primary attached.
Emulator: the error Code is right ("InvalidParameterValue") but the message is "The primary IP address of interface <eni-id> cannot be unassigned" — different fixed text, no "Value (…) for parameter privateIpAddress is invalid." prefix, no terminating period on AWS's sentence, and it substitutes the interface id from state where AWS substitutes the rejected address from the request.
Why: the code is the coarse EC2 catch-all InvalidParameterValue, so clients and operators discriminate these refusals by message text and by the offending value it quotes. A caller that parses the quoted value to report which address was rejected (the usual pattern when a batch of PrivateIpAddresses is submitted) finds an ENI id instead, and log/alarm patterns matched on AWS's wording never fire.
Fix: the UnassignPrivateIpAddresses handler's validation message — render AWS's template with the request's private IP address.

Cause 4 of 4: a VPC-peering bidirectional data-plane scenario never becomes observable — the check cannot complete at all. Failing check: ec2.dpeer-bidirectional-traffic-needs-the-peer-route-on-both-sides.
AWS: recorded behavior only. The scenario builds two VPCs (10.61.0.0/16 and 10.62.0.0/16) with one subnet each, a VPC peering connection that reaches pending-acceptance and then active after AcceptVpcPeeringConnection, a peer route in each route table, and one SSM-managed instance per side at a fixed private address serving an HTTP nonce on port 8080. On AWS each instance comes Online in SSM, answers its own listener, and then TCP flows both ways only while BOTH route tables hold the peer route: deleting one side's route blocks traffic in BOTH directions (curl exit 28, the VPC router dropping the packet) and leaves the peer's access log untouched, while restoring it brings traffic back both ways and the peering itself stays active throughout.
Emulator: the check never finishes — 'Error: Check timed out after 60.0s'. Nothing in the trajectory (peering state, SSM agent Online, the in-guest listener barrier, the five route legs) is reached, so no leg of the peering data plane is observable. Hypothesis: the fixture stalls on the same guest/data-plane gap other ec2 checks in this suite hit (an instance that never presents a bootable guest or whose in-guest commands produce no output), which stops the run before the first route leg; the timeout itself is all the replay reports.
Why: VPC peering plus route tables is the basic way two VPCs talk, and a client cannot verify any of it against the emulator: a scenario that should converge to "reachable both ways" or "blocked both ways" instead never produces an answer, so route-dependent reachability — including the asymmetric single-route case, which is the whole point of the peering contract — is untestable.
Fix: the peering/route data path and the instance guest it is observed through — the two sides' instances must come Online and serve their own listener so the legs run, and a peer route present on only one route table must drop traffic in both directions while the peering stays active.

Traces: ec2.op-contract-update-capacity-manager-organizations-access, ec2.capacity-manager-organizations-access-toggle-scopes-metric-data, ec2.ipam-discovered-accounts-max-results-below-minimum-rejected, ec2.op-contract-unassign-private-ip-addresses, ec2.dpeer-bidirectional-traffic-needs-the-peer-route-on-both-sides.

## Evidence
Cause 1 — ec2.op-contract-update-capacity-manager-organizations-access [mismatch]
Replay output:
  File "check_ec2_op_contract_update_capacity_manager_organizations_access.py", line 59, in run
    code, message = _error(lambda: ec2.update_capacity_manager_organizations_access(OrganizationsAccess=True, DryRun=True))
  AssertionError: expected a ClientError, but the call SUCCEEDED and returned {'CapacityManagerStatus': 'enabled', 'OrganizationsAccess': True, 'ResponseMetadata': {'HTTPStatusCode': 200, 'HTTPHeaders': {'content-type': 'text/xml;charset=UTF-8', ...}}}
Expected (AWS): DryRunOperation / "Request would have succeeded, but DryRun flag is set."; then on the non-DryRun call CapacityManager.OrganizationTrustedAccessDisabled / "This account can't access Capacity Manager with AWS Organizations. Enable trusted access or use account mode."; then on OrganizationsAccess=false InvalidParameterValue / "Capacity Manager doesn't have organizations access enabled."; GetCapacityManagerAttributes().OrganizationsAccess stays False throughout.
Actual (emulator): HTTP 200 with {CapacityManagerStatus: 'enabled', OrganizationsAccess: True} — no refusal, and the flag is flipped.

Cause 1 — ec2.capacity-manager-organizations-access-toggle-scopes-metric-data [mismatch]
Replay output:
  AssertionError: UpdateCapacityManagerOrganizationsAccess(OrganizationsAccess=True) unexpectedly succeeded on an account that is not an AWS Organizations management/delegated-administrator account
All earlier assertions passed (EnableCapacityManager(OrganizationsAccess=False) accepted; GetCapacityManagerAttributes reported OrganizationsAccess False), so the divergence is isolated to the toggle's entitlement gate.

Cause 2 — ec2.ipam-discovered-accounts-max-results-below-minimum-rejected [mismatch]
Replay output:
  AssertionError: real AWS rejects this call, but it SUCCEEDED and returned {'IpamDiscoveredAccounts': [{'AccountId': '…', 'DiscoveryRegion': 'us-west-2', 'LastAttemptedDiscoveryTime': …, 'LastSuccessfulDiscoveryTime': …}], 'ResponseMetadata': {'HTTPStatusCode': 200, …}}
Expected (AWS): GetIpamDiscoveredAccounts(IpamResourceDiscoveryId=<default discovery of a fresh IPAM>, DiscoveryRegion=<region>, MaxResults=1) -> InvalidMaxResults / "The number of requested max results must be between 100 and 1000."; MaxResults=100 accepted.
Actual (emulator): HTTP 200 with an IpamDiscoveredAccounts list.

Cause 3 — ec2.op-contract-unassign-private-ip-addresses [mismatch]
Replay output:
  File "check_ec2_op_contract_unassign_private_ip_addresses.py", line 67, in run
    assert message == (…)
  AssertionError: unexpected InvalidParameterValue message 'The primary IP address of interface eni-000000000000000fb cannot be unassigned'
Expected (AWS): Code InvalidParameterValue, Message "Value (<primary-ip>) for parameter privateIpAddress is invalid. The primary IP address of an interface cannot be unassigned."
Actual (emulator): Code InvalidParameterValue, Message "The primary IP address of interface <eni-id> cannot be unassigned".
The success leg (assign one secondary, unassign it, describe it gone with the primary retained) passed, so the divergence is isolated to the refusal message.

Cause 4 — ec2.dpeer-bidirectional-traffic-needs-the-peer-route-on-both-sides [mismatch]
Replay output:
  Error: Check timed out after 60.0s
Expected (AWS): the fixture converges (peering pending-acceptance -> active; both instances Online in SSM at 10.61.1.10 / 10.62.1.10 and answering their own nonce on 127.0.0.1:8080) and the five legs run: both routes present -> HTTP 200 with the peer's nonce in both directions and both access logs advance; delete one side's route -> blocked in both directions (curl rc 28) with the peer's access log untouched and the peering still active; restore -> reachable again; mirror the deletion on the other side -> blocked again; restore -> reachable.
Actual (emulator): the check produced no leg result at all before its budget expired.

## Steps to Reproduce
Cause 1: EnableCapacityManager(OrganizationsAccess=false); GetCapacityManagerAttributes -> OrganizationsAccess false. Then (a) UpdateCapacityManagerOrganizationsAccess(OrganizationsAccess=true, DryRun=true) — expect DryRunOperation "Request would have succeeded, but DryRun flag is set.", got HTTP 200; (b) UpdateCapacityManagerOrganizationsAccess(OrganizationsAccess=true) — expect CapacityManager.OrganizationTrustedAccessDisabled "This account can't access Capacity Manager with AWS Organizations. Enable trusted access or use account mode.", got HTTP 200 with OrganizationsAccess true; (c) UpdateCapacityManagerOrganizationsAccess(OrganizationsAccess=false) — expect InvalidParameterValue "Capacity Manager doesn't have organizations access enabled."; re-read GetCapacityManagerAttributes and confirm OrganizationsAccess never left false.

Cause 2: CreateIpam(OperatingRegions=[{RegionName: <region>}]) and take Ipam.DefaultResourceDiscoveryId. With client-side parameter validation disabled, GetIpamDiscoveredAccounts(IpamResourceDiscoveryId=<that id>, DiscoveryRegion=<region>, MaxResults=1) — expect InvalidMaxResults "The number of requested max results must be between 100 and 1000.", got HTTP 200. Then GetIpamDiscoveredAccounts(..., MaxResults=100) — accepted.

Cause 3: CreateVpc(10.214.0.0/16) -> CreateSubnet(10.214.1.0/24) -> CreateNetworkInterface(SubnetId); note NetworkInterface.PrivateIpAddress as the primary. AssignPrivateIpAddresses(NetworkInterfaceId, SecondaryPrivateIpAddressCount=1); UnassignPrivateIpAddresses(NetworkInterfaceId, PrivateIpAddresses=[<secondary>]) succeeds. Then UnassignPrivateIpAddresses(NetworkInterfaceId, PrivateIpAddresses=[<primary>]) — compare the Message against "Value (<primary>) for parameter privateIpAddress is invalid. The primary IP address of an interface cannot be unassigned."

Cause 4: Build two VPCs (10.61.0.0/16, 10.62.0.0/16) each with one subnet (10.61.1.0/24, 10.62.1.0/24), an internet gateway and a route table; CreateVpcPeeringConnection and AcceptVpcPeeringConnection, then CreateRoute for the peer CIDR in each route table. RunInstances one t3.micro AL2023 instance per side at 10.61.1.10 / 10.62.1.10 with an SSM instance profile, each serving an HTTP nonce on port 8080. Wait for both to report PingStatus Online, then via SendCommand curl the peer's address and compare: both routes present -> 200 with the peer's nonce both ways; DeleteRoute on one side -> blocked both ways; CreateRoute again -> reachable; repeat mirrored.

Replay: run_behavioral_suite and re-run checks ec2.op-contract-update-capacity-manager-organizations-access, ec2.capacity-manager-organizations-access-toggle-scopes-metric-data, ec2.ipam-discovered-accounts-max-results-below-minimum-rejected, ec2.op-contract-unassign-private-ip-addresses, ec2.dpeer-bidirectional-traffic-needs-the-peer-route-on-both-sides.
