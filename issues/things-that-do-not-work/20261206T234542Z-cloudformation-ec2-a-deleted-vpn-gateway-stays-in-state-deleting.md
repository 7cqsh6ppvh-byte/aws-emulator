Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudformation__ec2.deploy-ec2-customer-gateway-and-vpn-gateway-round-trip-and-delete
Issue-Key: cloudformation__ec2.deploy-ec2-customer-gateway-and-vpn-gateway-round-trip-and-delete|run#26|AssertionError|assert after_vgw[0]["State"] == "deleted", (
Issue-Commit: 5702356b82483e5debf93e9ae4a5331bbb049f60

# A deleted VPN gateway stays in state 'deleting' forever — DescribeVpnGateways never reports 'deleted'

> _Note: this issue was identified against the code base at commit `5702356b82483e5debf93e9ae4a5331bbb049f60`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DeleteVpnGateway

## Description
Cause 1 of 1: DeleteVpnGateway (here driven by a CloudFormation stack delete of AWS::EC2::VPNGateway) moves the virtual private gateway into `deleting` and leaves it there permanently; the gateway never reaches the terminal `deleted` state.

AWS: Smithy models VpnGateway.State as the enum `VpnState` with values `pending`, `available`, `deleting`, `deleted` (com.amazonaws.ec2#VpnState). `deleting` is a transient state: after DeleteVpnGateway (or the stack delete that calls it) completes, the gateway record is still readable by id through DescribeVpnGateways and reports State `deleted`. The sibling customer gateway in the same stack behaves the same way and the emulator already gets that one right (`deleted`), which shows the expected terminal-state pattern.

Emulator: once the stack delete has reached DELETE_COMPLETE, DescribeVpnGateways(VpnGatewayIds=[<vgw id>]) still returns the gateway with State `deleting`. The record is never advanced to `deleted`, so the state is permanently non-terminal.

Why: a client that waits for a virtual private gateway to be gone — the documented way to sequence a VPN teardown, and what the AWS CLI/SDK `vpn_gateway_deleted`-style polling does — never observes the terminal state and either loops until its own timeout or concludes the delete failed. Orchestration that gates a follow-up action (deleting the VPC, re-creating a gateway with the same attachment) on `deleted` stalls even though CloudFormation has already reported the stack gone.

Fix: the DeleteVpnGateway handler and the VPN-gateway state in EC2 state (services/service-com-amazonaws-ec2-amazonec2/src/ops/delete_vpn_gateway.rs) — the delete must settle the record to the terminal `deleted` state, as the customer-gateway path already does, rather than parking it in `deleting`.

Traces: cloudformation__ec2.deploy-ec2-customer-gateway-and-vpn-gateway-round-trip-and-delete.

## Evidence
Expected (AWS): after the stack delete, DescribeVpnGateways by the gateway's own id returns one VpnGateway whose State is 'deleted'.

Actual (emulator): AssertionError: expected the deleted vpn gateway's State to be 'deleted', got 'deleting'

The same check's earlier assertion on the customer gateway (State == 'deleted' after the same stack delete) passed, so only the VPN-gateway path is wrong.

## Steps to Reproduce
1. Build and boot the emulator.
2. Create a CloudFormation stack containing an AWS::EC2::CustomerGateway and an AWS::EC2::VPNGateway (Type ipsec.1, with an AmazonSideAsn), both tagged, and wait for CREATE_COMPLETE.
3. Confirm DescribeVpnGateways reports the gateway State 'available'.
4. Delete the stack and wait for DELETE_COMPLETE.
5. Call ec2:DescribeVpnGateways(VpnGatewayIds=[<the Ref'd vgw id>]) and observe State 'deleting' instead of 'deleted' (the customer gateway in the same stack correctly reads 'deleted').
