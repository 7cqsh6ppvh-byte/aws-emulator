Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: kafka.deploy-cfn-msk-cluster-active-and-reachable kafka.deploy-msk-cluster-cfn-brokers-usable kafka.deploy-msk-cluster-cfn-scram-auth-enforced kafka.topic-partition-message-ordering-preserved
Issue-Shape-Id: com.amazonaws.kafka#Kafka
Issue-Key: kafka.deploy-cfn-msk-cluster-active-and-reachable|run#9|AssertionError|assert info["State"] == "ACTIVE", (
Issue-Key: kafka.deploy-msk-cluster-cfn-brokers-usable|run#9|AssertionError|assert info["State"] == "ACTIVE", f"expected cluster state ACTIVE after CREATE_COMPLETE, got {info['State']!r}"
Issue-Key: kafka.deploy-msk-cluster-cfn-scram-auth-enforced|run#8|AssertionError|assert info["State"] == "ACTIVE", f"expected ACTIVE, got {info['State']}"
Issue-Key: kafka.topic-partition-message-ordering-preserved|_wait_cluster_active#4|Timeout|time.sleep(interval_s)
Issue-Commit: fda28f3dd3639e3dff21cc0d82d353c2b43db885

# MSK: a CloudFormation-deployed AWS::MSK::Cluster reaches CREATE_COMPLETE while DescribeClusterV2 still reports CREATING, and the public SASL/SCRAM cluster bring-up for the single-partition ordering contract never settles (2 causes)

> _Note: this issue was identified against the code base at commit `fda28f3dd3639e3dff21cc0d82d353c2b43db885`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

> _RESOLVED. Cause 1 is fixed: the `AWS::MSK::Cluster` and `AWS::MSK::ServerlessCluster` resource
> provider now holds the resource IN_PROGRESS and polls `DescribeClusterV2` until the cluster reads
> `ACTIVE` (and fails the resource for a state no cluster returns to `ACTIVE` from), so
> `CREATE_COMPLETE` implies `ACTIVE`. Cause 2's spans were already implemented and are pinned by
> `services/service-com-amazonaws-kafka-kafka/tests/all/public_scram_ordered_delivery.rs`._
>
> _Still failing, on a cause this report does NOT own: `kafka.topic-partition-message-ordering-preserved`
> and `kafka.deploy-cfn-msk-cluster-active-and-reachable` now diverge where the check dials the
> published bootstrap broker host — the harness refuses `b-<n>.<cluster>.<id>.c<n>.kafka.<region>.localhost`
> as not one of the emulator's own hosts. That is the bootstrap-broker host-ownership cause of
> `20261204T041041Z-kafka-getbootstrapbrokers-publishes-per-broker-hosts-b-n-cluster.md` and
> `20261126T200529Z-kafka-getbootstrapbrokers-advertises-one-distinct-broker-host-for-a.md`: N distinctly
> named broker hosts that an external client may dial cannot both hold while the core binds every
> resource listener on one address (`vendor/server/src/listeners.rs`), so the remaining work belongs to
> that family's report, not to this one._

## Operation
DescribeClusterV2

## Description
TWO net-new root causes in the kafka (Amazon MSK) service, each grounded in failing behavioral checks of this replay that the suite report marked neither ALREADY FILED nor OWNED by an open issue. Both appear under the '### kafka' heading but live in different places (the provisioned-cluster CREATING->ACTIVE transition as a CloudFormation deployment observes it, vs. the full public SASL/SCRAM bring-up chain the native ordering contract needs), and EACH must be closed before this issue is submitted.

=== Cause 1 of 3... (3 causes are NOT claimed; this issue has exactly 2 causes) ===

=== Cause 1 of 2: a CloudFormation stack containing AWS::MSK::Cluster reports CREATE_COMPLETE while DescribeClusterV2 on the stack's own ClusterArn output still answers State 'CREATING'. (Failing checks: kafka.deploy-cfn-msk-cluster-active-and-reachable, kafka.deploy-msk-cluster-cfn-brokers-usable, kafka.deploy-msk-cluster-cfn-scram-auth-enforced.)
AWS: Smithy com.amazonaws.kafka#Kafka — CreateClusterV2 POST /api/v2/clusters 200 (output clusterArn/clusterName/state: ClusterState/clusterType); DescribeClusterV2 GET /api/v2/clusters/{ClusterArn} 200 (output clusterInfo: Cluster, with State: ClusterState); GetBootstrapBrokers GET /v1/clusters/{ClusterArn}/bootstrap-brokers 200. ClusterState = [ACTIVE, CREATING, DELETING, FAILED, HEALING, MAINTENANCE, REBOOTING_BROKER, UPDATING]. AWS's CloudFormation resource provider for AWS::MSK::Cluster is not complete until the underlying cluster has finished provisioning: the stack stays CREATE_IN_PROGRESS for the whole CREATING window and only transitions the resource (and therefore the stack) to CREATE_COMPLETE once DescribeClusterV2/DescribeCluster report State 'ACTIVE' and the GetBootstrapBrokers endpoints and broker ENIs exist. Consequently, on AWS, a DescribeClusterV2 issued immediately after the stack's CREATE_COMPLETE always reads 'ACTIVE', and GetBootstrapBrokers returns one distinct DNS-resolvable host per broker node. That CREATE_COMPLETE implies ACTIVE is the contract these checks assert; it is recorded behavior plus the modeled state enum, not a per-run value.
Emulator: all three checks create the stack, the stack create waiter reaches CREATE_COMPLETE (no resource-level failure reason is reported), the ClusterArn stack output resolves, and the very next DescribeClusterV2 on that ARN answers ClusterInfo.State 'CREATING'. The three assertions fail respectively with 'AssertionError: cluster is \'CREATING\' right after stack CREATE_COMPLETE; a CFN deploy that reports success before the underlying cluster is actually ACTIVE is a stub', 'AssertionError: expected cluster state ACTIVE after CREATE_COMPLETE, got \'CREATING\'' and 'AssertionError: expected ACTIVE, got CREATING'. Nothing is refused — the HTTP calls all succeed; the divergence is purely the state the cluster is left in relative to the stack's reported completion. Hypothesis (the replay shows only the two observations): either the AWS::MSK::Cluster resource provider in the CloudFormation layer does not gate CREATE_COMPLETE on the cluster's lifecycle state at all (it creates and returns immediately), or the kafka state layer never advances a provisioned cluster out of CREATING on the DescribeClusterV2 read path, or both.
Why: every client that deploys MSK through infrastructure-as-code is told the cluster is ready and then immediately issues the calls AWS only allows on an ACTIVE cluster — GetBootstrapBrokers, CreateTopic, BatchAssociateScramSecret, UpdateConnectivity — and gets refusals, empty bootstrap strings or unroutable brokers. A CDK/CFN stack that 'succeeds' but leaves the resource unusable is worse than a failing deploy: the deploy pipeline proceeds, and the failure surfaces far from its cause.
Fix: the AWS::MSK::Cluster resource provider in the cloudformation service's resource layer (it must hold the resource IN_PROGRESS and poll the cluster's state until ACTIVE before signalling CREATE_COMPLETE, and fail the resource if it reaches FAILED), together with the kafka service's cluster state layer / DescribeClusterV2 read path, which must actually advance a provisioned cluster CREATING -> ACTIVE within an AWS-sized provisioning window so that gate can ever be satisfied. Note the existing OPEN issue 20261203T010705Z-kafka-msk-cluster-topic-lifecycle-describecluster-v1-reports-active.md: its Cause 1 is the v1/v2 State disagreement for a freshly created cluster and it does NOT cover these three CFN deploy checks (the suite reported them unowned); if a fixer closes the state-advance half together with that issue, it must re-replay the three check ids listed here explicitly.
Traces: kafka.deploy-cfn-msk-cluster-active-and-reachable, kafka.deploy-msk-cluster-cfn-brokers-usable, kafka.deploy-msk-cluster-cfn-scram-auth-enforced.

=== Cause 2 of 2: the public SASL/SCRAM provisioned-cluster bring-up chain never settles, so the per-partition FIFO ordering contract over the native Kafka protocol reaches no verdict at all. (Failing check: kafka.topic-partition-message-ordering-preserved.)
AWS: Smithy CreateClusterV2 POST /api/v2/clusters 200 -> DescribeClusterV2 GET /api/v2/clusters/{ClusterArn} State reaches 'ACTIVE'; UpdateConnectivity turns PublicAccess to SERVICE_PROVIDED_EIPS and the cluster returns to 'ACTIVE'; BatchAssociateScramSecret 200; CreateTopic then DescribeTopic GET /v1/clusters/{ClusterArn}/topics/{TopicName} 200 with Status: TopicState = [CREATING, UPDATING, DELETING, ACTIVE] settling to 'ACTIVE'; GetBootstrapBrokers returns a non-empty BootstrapBrokerStringPublicSaslScram (and BootstrapBrokerStringPublicSaslIam) once public access is on. Twenty-five records produced in order to a single-partition topic are consumed back in exactly that order — the per-partition FIFO guarantee. Recorded behavior: every one of those spans completes well inside the check's own AWS-sized waiters.
Emulator: the check reaches no verdict — it is killed with the bare detail 'Error: Check timed out after 60.0s'. There is no HTTP status, no error code and no exception frame, so no assertion was evaluated and nothing was refused. The blocking spans, read from the check source, are all AWS-sized and none is absorbable by the ceiling when a state never settles: _wait_cluster_active polls DescribeClusterV2 for 'ACTIVE' at 30 s / 1800 s after CreateClusterV2 (2 brokers, kafka.m5.large, SASL/SCRAM + IAM, a CreateConfiguration with allow.everyone.if.no.acl.found=false), then the same 30 s / 1800 s wait again after UpdateConnectivity, then _grant_scram_acls polls GetBootstrapBrokers for BootstrapBrokerStringPublicSaslIam at 15 s / 300 s, then _wait_topic_active polls DescribeTopic for Status 'ACTIVE' at 5 s / 180 s, then _bootstrap_servers polls GetBootstrapBrokers for BootstrapBrokerStringPublicSaslScram at 15 s / 300 s. Hypothesis (the output names no frame): the first DescribeClusterV2 poll for 'ACTIVE' consumes the whole budget, i.e. the provisioned cluster stays CREATING indefinitely on the read path — the same unsettled transition Cause 1 exposes from the CloudFormation side, here reached directly through the API.
Why: a client cannot bring up an MSK cluster and use it at all. Every produce/consume contract, every SCRAM or IAM authentication path and every ordering guarantee is unreachable, and a caller polling DescribeClusterV2 the way the AWS SDK waiters do cannot distinguish 'still provisioning' from 'will never provision' — it simply hangs until its own deadline.
Fix: the kafka service's cluster and topic state layer plus the DescribeClusterV2 / DescribeTopic / GetBootstrapBrokers read paths: a created provisioned cluster must advance CREATING -> ACTIVE within a few probes at an AWS-sized cadence, UpdateConnectivity must return it to ACTIVE, a created topic's Status must settle to ACTIVE, and the public SASL/SCRAM and SASL/IAM bootstrap broker strings must become non-empty once public access is enabled — so the native data plane can then be exercised. Related OPEN issues that the suite did NOT report as owning this failure: 20261125T225220Z-kafka-msk-bring-up-never-completes-inside-a-client.md, 20261203T170413Z-kafka-msk-end-to-end-scram-cluster-topic-lifecycle.md and 20261124T060000Z-kafka-msk-asynchronous-spans-outlast-a-client-sized-poll-scram-consume-and-the-cluster-replicator-guards.md describe the same family of unsettled spans for other check ids; this check id carries no owner, so it is filed here. A fixer closing it alongside those must re-replay this check id explicitly.
Traces: kafka.topic-partition-message-ordering-preserved.

Per-run values in this replay — generated cluster/topic/stack names, ARNs, account id, region, hosts, ports, subnet/security-group/ENI ids, timestamps and request ids — are not requirements. The requirements are that a CloudFormation AWS::MSK::Cluster resource is only CREATE_COMPLETE once the cluster reads ACTIVE, and that the cluster/topic/bootstrap-broker spans settle terminally within an AWS-sized client budget.

## Evidence
Behavioral suite simparity-behavioral-aws-v1 replayed against the emulator built from this checkout (branch issues/finder-wi-7d99bf3abdac4fae835f90f8543a57c2-1796334237822): 195/239 passed (81.6%), 31 mismatched, 13 errored, 0 skipped, 0 unloadable; bootstrap_signal false (the emulator served). kafka: 192/229 (84%), 37 failed — 33 of those are reported OWNED by open issues and were skipped. The four checks below carry no owner and no blocking stub, and all appear under the '### kafka' heading.

Cause 1 — three mismatches, exactly as replayed:
  [mismatch] kafka.deploy-cfn-msk-cluster-active-and-reachable
    File "check_kafka_deploy_cfn_msk_cluster_active_and_reachable.py", line 95, in run
      assert info["State"] == "ACTIVE", (...)
    AssertionError: cluster is 'CREATING' right after stack CREATE_COMPLETE; a CFN deploy that reports success before the underlying cluster is actually ACTIVE is a stub
  [mismatch] kafka.deploy-msk-cluster-cfn-brokers-usable
    File "check_kafka_deploy_msk_cluster_cfn_brokers_usable.py", line 39, in run
      assert info["State"] == "ACTIVE", f"expected cluster state ACTIVE after CREATE_COMPLETE, got {info['State']!r}"
    AssertionError: expected cluster state ACTIVE after CREATE_COMPLETE, got 'CREATING'
  [mismatch] kafka.deploy-msk-cluster-cfn-scram-auth-enforced
    File "check_kafka_deploy_msk_cluster_cfn_scram_auth_enforced.py", line 39, in run
      assert info["State"] == "ACTIVE", f"expected ACTIVE, got {info['State']}"
    AssertionError: expected ACTIVE, got CREATING
  In each case the steps BEFORE the assertion passed, which pins the divergence: CreateStack was accepted, the stack_create_complete waiter (Delay 2, up to 1350 attempts in the first check) returned CREATE_COMPLETE with no FAILED resource events, and DescribeStacks produced the ClusterArn output that the DescribeClusterV2 call then used.
  Expected: DescribeClusterV2(ClusterArn=<stack output>) issued immediately after the stack reports CREATE_COMPLETE answers ClusterInfo.State == 'ACTIVE' (the first check then asserts GetBootstrapBrokers yields 2 distinct DNS-resolvable broker hosts for NumberOfBrokerNodes=2).
  Actual: State == 'CREATING'; the stack reported success before the cluster was provisioned.

Cause 2 — kafka.topic-partition-message-ordering-preserved [mismatch], exactly as replayed:
  'Error: Check timed out after 60.0s'
That is the whole detail: no HTTP status line, no error code, no exception frame — no assertion was evaluated and nothing was refused (a 501 or any modeled refusal would at least have been a response the check could report). Waiter cadences read from the check source: _wait_cluster_active = DescribeClusterV2 every 30 s up to 1800 s for State 'ACTIVE' (raises on 'FAILED'), invoked once after CreateClusterV2 and once after UpdateConnectivity(PublicAccess=SERVICE_PROVIDED_EIPS); _grant_scram_acls = GetBootstrapBrokers every 15 s up to 300 s for BootstrapBrokerStringPublicSaslIam; _wait_topic_active = DescribeTopic every 5 s up to 180 s for Status 'ACTIVE'; _bootstrap_servers = GetBootstrapBrokers every 15 s up to 300 s for BootstrapBrokerStringPublicSaslScram.
  Expected: the cluster reaches ACTIVE, public access is enabled and it returns to ACTIVE, the SCRAM secret associates, the single-partition topic reaches Status 'ACTIVE', the public SASL/SCRAM bootstrap string is non-empty, and 25 records produced in order are consumed back in exactly that order.
  Actual: no verdict — the first waiter never resolves.

Smithy cited (services/service-com-amazonaws-kafka-kafka/smithy-model/com-amazonaws-kafka-kafka.json): CreateClusterV2 POST /api/v2/clusters 200 (clusterArn/clusterName/state/clusterType); DescribeClusterV2 GET /api/v2/clusters/{ClusterArn} 200 (clusterInfo: Cluster); GetBootstrapBrokers GET /v1/clusters/{ClusterArn}/bootstrap-brokers 200 (bootstrapBrokerString, bootstrapBrokerStringPublicSaslScram, bootstrapBrokerStringPublicSaslIam, ...); DescribeTopic GET /v1/clusters/{ClusterArn}/topics/{TopicName} 200 (status: TopicState). Enums: ClusterState [ACTIVE, CREATING, DELETING, FAILED, HEALING, MAINTENANCE, REBOOTING_BROKER, UPDATING]; TopicState [CREATING, UPDATING, DELETING, ACTIVE].

## Steps to Reproduce
Boot the emulator built from this checkout and exercise the cloudformation and kafka endpoints; re-replay each named check id to confirm.

Cause 1 (CREATE_COMPLETE before ACTIVE):
1. Pick an ACTIVE Kafka version from ListKafkaVersions and two subnets in distinct AZs plus a security group.
2. CreateStack with a template whose only resource is an AWS::MSK::Cluster (ClusterName, KafkaVersion, NumberOfBrokerNodes 2, BrokerNodeGroupInfo.InstanceType kafka.m5.large, ClientSubnets the two subnets, SecurityGroups the sg) and an Outputs entry exporting !Ref / !GetAtt Arn as ClusterArn.
3. Wait with the stack_create_complete waiter; assert it reaches CREATE_COMPLETE with no FAILED resource events (holds today).
4. Immediately call DescribeClusterV2(ClusterArn=<the ClusterArn output>) and assert ClusterInfo.State == 'ACTIVE' — the emulator answers 'CREATING'.
5. Also assert GetBootstrapBrokers on that ARN returns a bootstrap string with one distinct host per broker node, and that the stack stayed CREATE_IN_PROGRESS for as long as the cluster read CREATING.
6. Repeat with a SASL/SCRAM-only cluster template (ClientAuthentication.Sasl.Scram.Enabled true) and with a topic-creating variant.
7. Replay kafka.deploy-cfn-msk-cluster-active-and-reachable, kafka.deploy-msk-cluster-cfn-brokers-usable and kafka.deploy-msk-cluster-cfn-scram-auth-enforced.

Cause 2 (public SASL/SCRAM bring-up settles):
1. Create a VPC with two subnets in distinct AZs, an IGW/route table and a security group allowing TCP 9196 and 9198.
2. CreateConfiguration with ServerProperties 'allow.everyone.if.no.acl.found=false'.
3. CreateClusterV2 with Provisioned = {KafkaVersion '3.9.x', NumberOfBrokerNodes 2, ClientAuthentication.Sasl{Scram.Enabled true, Iam.Enabled true}, EncryptionInfo.EncryptionInTransit{ClientBroker TLS, InCluster true}, BrokerNodeGroupInfo{kafka.m5.large, the two subnets, the sg, ConnectivityInfo.PublicAccess.Type DISABLED}, ConfigurationInfo the configuration}.
4. Poll DescribeClusterV2 every 30 s and assert State reaches 'ACTIVE' within a client-sized budget — this is where the emulator spends the whole budget.
5. UpdateConnectivity(PublicAccess.Type SERVICE_PROVIDED_EIPS) with the CurrentVersion; poll back to 'ACTIVE'.
6. BatchAssociateScramSecret with an AmazonMSK_* secret; CreateTopic(PartitionCount=1, ReplicationFactor=2) and poll DescribeTopic until Status == 'ACTIVE'.
7. Poll GetBootstrapBrokers until BootstrapBrokerStringPublicSaslScram is non-empty; produce 25 ordered records over SASL_SSL/SCRAM-SHA-512 and consume them from the earliest offset, asserting the exact order is preserved.
8. Replay kafka.topic-partition-message-ordering-preserved.
