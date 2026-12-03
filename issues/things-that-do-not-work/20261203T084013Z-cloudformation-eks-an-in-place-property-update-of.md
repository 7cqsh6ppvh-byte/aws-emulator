Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudformation__eks.cfn-eks-private-cluster-in-place-update-serves-oidc-discovery-then-not-found
Issue-Key: cloudformation__eks.cfn-eks-private-cluster-in-place-update-serves-oidc-discovery-then-not-found|_expect#29|AssertionError|raise AssertionError(
Issue-Commit: ff9c4ef3f9d9d89529057815151623101081cdcd

# cloudformation__eks: an in-place property update of AWS::EKS::Cluster is refused with NotImplemented, so a tags-only UpdateStack ends UPDATE_ROLLBACK_COMPLETE instead of UPDATE_COMPLETE

> _Note: this issue was identified against the code base at commit `ff9c4ef3f9d9d89529057815151623101081cdcd`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
UpdateStack

## Description
Cause 1 of 1: the CloudFormation AWS::EKS::Cluster resource handler implements no update path at all — it fails the resource on ANY property change, including an update AWS performs in place with no interruption (a Tags change), so the stack update rolls back and the cluster is never reconciled with the template.

AWS: AWS::EKS::Cluster declares Tags as an updatable property requiring no interruption; CloudFormation reconciles it through the EKS tagging API, and other updatable members (Version, Logging, ResourcesVpcConfig endpoint access, AccessConfig, UpgradePolicy, ZonalShiftConfig, ComputeConfig, StorageConfig, KubernetesNetworkConfig) through UpdateClusterConfig/UpdateClusterVersion. Smithy (eks): TagResource POST /tags/{resourceArn} with required resourceArn + tags (TagMap, @length min 1 max 50), errors BadRequestException(400)/NotFoundException(404); UpdateClusterConfig POST /clusters/{name}/update-config accepting resourcesVpcConfig, logging, accessConfig, upgradePolicy, zonalShiftConfig, computeConfig, kubernetesNetworkConfig, storageConfig, deletionProtection, returning an Update. Recorded behavior: UpdateStack on a template whose only change is the AWS::EKS::Cluster Tags value settles UPDATE_COMPLETE; the Cluster resource's new events are exactly UPDATE_IN_PROGRESS -> UPDATE_COMPLETE (optionally with one extra UPDATE_IN_PROGRESS whose reason is the fixed text 'Eventual consistency check initiated'), with NO reason 'Requested update requires the creation of a new physical resource; hence creating one.' — i.e. no replacement; the physical id on the completing event is still the cluster name; the stack Outputs (Ref, GetAtt Arn/Endpoint/OpenIdConnectIssuerUrl) are unchanged; DescribeCluster keeps the same arn and createdAt and now reports the new tag value.

Emulator: the update fails the resource and rolls the whole stack back. DescribeStacks reports StackStatus 'UPDATE_ROLLBACK_COMPLETE' with StackStatusReason 'The following resource(s) failed to update: [Cluster].', and DescribeStackEvents carries the Cluster row ('Cluster', 'UPDATE_FAILED', 'NotImplemented: this emulator does not change the properties of an existing AWS::EKS::Cluster in place; the resource was left as it is.'). That reason is entirely the emulator's own wording announcing an unimplemented handler path; the fixed text here is the whole sentence and the only request-derived part is the logical id 'Cluster' in the stack-level reason (the logical id of whichever AWS::EKS::Cluster resource was updated). No tag change ever reaches EKS, so DescribeCluster still reports the pre-update tags.

Why: no CloudFormation or CDK stack can ever change an existing EKS cluster — not its tags, not its endpoint access, not its logging, not its Kubernetes version. Every such UpdateStack rolls back, and the failure is reported as a resource update failure of the client's template rather than a missing emulator capability, so a client cannot distinguish an invalid template from an unimplemented handler and any change-then-verify flow (including CDK redeploys of an unchanged-but-retagged cluster) is dead. Because the rollback is reported as UPDATE_ROLLBACK_COMPLETE the stack is also left describing a template the live cluster does not match.

Fix: the AWS::EKS::Cluster resource handler in the CloudFormation emulator's resource registry — give it an update path that diffs the old and new properties, applies a Tags-only delta through the eks tagging API (TagResource/UntagResource) and the other updatable members through UpdateClusterConfig/UpdateClusterVersion, keeping the same physical resource id (the cluster name) and emitting the plain UPDATE_IN_PROGRESS -> UPDATE_COMPLETE event pair with no replacement reason; only a change to a create-only property should force replacement, and a genuine EKS refusal should be relayed in EKS's own wording instead of an emulator-authored NotImplemented. Related but distinct open issues, neither of which covers the AWS::EKS::Cluster update path: 20261117T115837Z-cloudformation-eks-the-aws-eks-cluster-resource-handler.md (the same handler refusing ComputeConfig on CREATE) and 20261201T000415Z-cloudformation-ec2-elbv2-an-in-place-property-update.md (the same NotImplemented shape on AWS::ElasticLoadBalancingV2::Listener).

Traces: cloudformation__eks.cfn-eks-private-cluster-in-place-update-serves-oidc-discovery-then-not-found (step 2, the tags-only UpdateStack).

## Evidence
cloudformation__eks.cfn-eks-private-cluster-in-place-update-serves-oidc-discovery-then-not-found:
  AssertionError: stack ended 'UPDATE_ROLLBACK_COMPLETE' ('The following resource(s) failed to update: [Cluster]. '), expected 'UPDATE_COMPLETE'; failed events: [('Cluster', 'UPDATE_FAILED', 'NotImplemented: this emulator does not change the properties of an existing AWS::EKS::Cluster in place; the resource was left as it is.')]

Expected (AWS): DescribeStacks StackStatus 'UPDATE_COMPLETE'; the Cluster resource's new events are UPDATE_IN_PROGRESS -> UPDATE_COMPLETE (an extra UPDATE_IN_PROGRESS whose reason is 'Eventual consistency check initiated' is permitted), the first reason is NOT 'Requested update requires the creation of a new physical resource; hence creating one.', and the completing event's PhysicalResourceId is still the cluster name; stack Outputs are byte-identical to before the update; DescribeCluster reports the same arn and createdAt and tags {sim2real: <stack tag>, sim2real-step: <new template value>}.

Actual (emulator): StackStatus 'UPDATE_ROLLBACK_COMPLETE', StackStatusReason 'The following resource(s) failed to update: [Cluster].', and one UPDATE_FAILED event on the cluster with the emulator-authored reason quoted above. The cluster's tags are left at their pre-update values.

## Steps to Reproduce
1. CreateStack with a template containing an AWS::IAM::Role assumable by eks.amazonaws.com (ManagedPolicyArns: AmazonEKSClusterPolicy) and an AWS::EKS::Cluster with Name, Version (the region's DescribeClusterVersions defaultOnly version), RoleArn: GetAtt role Arn, ResourcesVpcConfig {SubnetIds: private subnets, EndpointPublicAccess: false, EndpointPrivateAccess: true}, UpgradePolicy {SupportType: STANDARD} and Tags [{Key: sim2real-step, Value: v1}]; Capabilities CAPABILITY_IAM. Poll DescribeStacks to CREATE_COMPLETE.
2. Record the current EventIds via DescribeStackEvents, then UpdateStack with the SAME template except the cluster's tag value changed to v2.
3. Poll DescribeStacks until terminal: it reports UPDATE_ROLLBACK_COMPLETE with reason 'The following resource(s) failed to update: [Cluster].' instead of UPDATE_COMPLETE, and DescribeStackEvents shows the Cluster UPDATE_FAILED with 'NotImplemented: this emulator does not change the properties of an existing AWS::EKS::Cluster in place; the resource was left as it is.'
4. DescribeCluster on the cluster name: its tags still show sim2real-step=v1, so the templated change never reached EKS.
