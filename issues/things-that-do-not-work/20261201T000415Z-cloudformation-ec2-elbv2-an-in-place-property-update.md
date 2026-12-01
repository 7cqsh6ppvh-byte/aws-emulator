Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudformation__ec2__elbv2.cfn-elbv2-listener-fixed-response-in-place-update-retained-replacement-then-not-found
Issue-Key: cloudformation__ec2__elbv2.cfn-elbv2-listener-fixed-response-in-place-update-retained-replacement-then-not-found|_expect#32|AssertionError|raise AssertionError(
Issue-Commit: c2a60fd87bb87043874ef5a6d9d298a695072a53

# cloudformation__ec2__elbv2: an in-place property update of AWS::ElasticLoadBalancingV2::Listener is refused with NotImplemented, so the stack ends UPDATE_ROLLBACK_COMPLETE

> _Note: this issue was identified against the code base at commit `c2a60fd87bb87043874ef5a6d9d298a695072a53`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
UpdateStack

## Description
Cause 1 of 1: CloudFormation cannot update an existing ELBv2 Listener resource in place.
AWS: changing properties of an AWS::ElasticLoadBalancingV2::Listener that are not replacement-forcing — here the default action's FixedResponseConfig (StatusCode, MessageBody) — is applied to the existing listener through ModifyListener: the physical id (ListenerArn) is unchanged, the logical resource goes UPDATE_IN_PROGRESS -> UPDATE_COMPLETE and the stack reaches UPDATE_COMPLETE; the listener then serves the new fixed response. Smithy: elasticloadbalancingv2 ModifyListener takes an existing ListenerArn plus Port/Protocol/SslPolicy/Certificates/DefaultActions/AlpnPolicy/MutualAuthentication, i.e. the service supports exactly this in-place change; the CloudFormation resource maps the update onto it.
Emulator: the listener's update is refused outright. The resource event is UPDATE_FAILED with reason 'NotImplemented: this emulator does not change the properties of an existing AWS::ElasticLoadBalancingV2::Listener in place; the resource was left as it is.' and the stack ends UPDATE_ROLLBACK_COMPLETE with StatusReason 'The following resource(s) failed to update: [Listener]. ' (fixed text; the variable part is the logical id of the resource that failed). The later replacement phase of the scenario is never reached.
Why: any stack containing an ELBv2 listener can never be edited — every template change touching the listener rolls the whole stack back, so listener ports, certificates, SSL policies and default actions are frozen at creation for CloudFormation users.
Fix: the update path of the AWS::ElasticLoadBalancingV2::Listener resource handler in the CloudFormation resource layer (map a non-replacing property diff onto ELBv2 ModifyListener instead of returning NotImplemented).
Traces: cloudformation__ec2__elbv2.cfn-elbv2-listener-fixed-response-in-place-update-retained-replacement-then-not-found. Open issue 20261111T111216Z-cloudformation-ec2-elbv2-4-net-new-causes-in-cloudformation-provisioned-elbv2.md lists this check id, but its causes are the ListenerRule in-place update, internal-LB ENIs, a stale DescribeListeners read and replacement events — it does not carry the Listener resource's update path, and the replay report does not mark this failure as owned by it.

## Evidence
AssertionError: stack ended 'UPDATE_ROLLBACK_COMPLETE' ('The following resource(s) failed to update: [Listener]. '), expected 'UPDATE_COMPLETE'; failed events: [('Listener', 'UPDATE_FAILED', 'NotImplemented: this emulator does not change the properties of an existing AWS::ElasticLoadBalancingV2::Listener in place; the resource was left as it is.')]
Expected: Listener UPDATE_IN_PROGRESS -> UPDATE_COMPLETE on the same ListenerArn and the stack at UPDATE_COMPLETE (AWS applies the change via ModifyListener).

## Steps to Reproduce
CreateStack with a VPC, two subnets and an AWS::ElasticLoadBalancingV2::LoadBalancer plus an AWS::ElasticLoadBalancingV2::Listener whose DefaultActions is a fixed-response (e.g. StatusCode '503', MessageBody 'listener revision one'); wait for CREATE_COMPLETE. Then UpdateStack with only the FixedResponseConfig changed (StatusCode '200', a new MessageBody) and poll DescribeStacks/DescribeStackEvents: the Listener resource reports UPDATE_FAILED with the NotImplemented reason and the stack ends UPDATE_ROLLBACK_COMPLETE.
