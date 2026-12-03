Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ec2__ecs__elasticache.e2e-tgwc-ecs-elasticache-transit-gateway-connectivity-lifecycle
Issue-Key: ec2__ecs__elasticache.e2e-tgwc-ecs-elasticache-transit-gateway-connectivity-lifecycle|_poll#3|Timeout|last = probe()
Issue-Commit: de695604456ea39f6c25ba2d99943fb92a84ad7b

# ec2__ecs__elasticache: the transit-gateway / ElastiCache connectivity-diagnosis estate reaches no verdict — the deploy+diagnose+destroy lifecycle never settles inside the replay cap

> _Note: this issue was identified against the code base at commit `de695604456ea39f6c25ba2d99943fb92a84ad7b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateStack

## Description
One net-new root cause, grounded in the single failing ec2__ecs__elasticache check of this run that the replay report marks neither ALREADY FILED nor OWNED (no open issue carries this check's replay key; the open 20261203T032928Z-ec2-ecs-elasticache-the-transit-gateway-elasticache-connectivity.md describes the same symptom but is not bound to that key and so does not cover it — this filing re-grounds that cause rather than adding a second one, and the two should be closed together).

Cause 1 of 1: the four-phase lifecycle (deploy, solve, cleanup, destroy) over a CloudFormation estate that joins an ECS service, a memcached ElastiCache cluster and a transit gateway makes no gradable progress: the run is killed at the harness ceiling with nothing asserted — neither the deploy, nor the diagnosis trajectory, nor the destroy.

AWS: the estate is provisioned by cloudformation:CreateStack and torn down by DeleteStack, and the diagnosis reads it with a fixed first-use trajectory of plain Describe calls — ecs:DescribeServices, ec2:DescribeSubnets, ec2:DescribeRouteTables, elasticache:DescribeCacheClusters, elasticache:DescribeCacheSubnetGroups, ec2:DescribeSecurityGroups, ec2:DescribeTransitGateways, ec2:DescribeTransitGatewayAttachments, ec2:SearchTransitGatewayRoutes. Each of those is a modeled read whose happy path is a 200 and whose state must settle: the stack must reach a terminal CREATE_* status and the memcached cluster must reach 'available' (and, on teardown, leave 'deleting' for gone). The template's own semantics are recorded behavior only; no call in this flow is a refusal, so there is no diverging HTTP status, error code or error message to quote — the divergence is that no terminal state is ever produced for a client to read.

Emulator: the replay output for this check is exactly `Error: Check timed out after 60.0s` — killed at the harness ceiling with no assertion reached and no traceback, i.e. nothing in the deploy/solve/cleanup/destroy sequence settled in the window the replay allows. The check's own budget is far larger (its stack deadline is 1500 s, sized for the memcached cluster that 'dominates both ends: minutes to create, minutes to delete'), so the cut is not the check being impatient.

Why: a client deploying this estate blocks on DescribeStacks reaching a terminal status and on DescribeCacheClusters reporting 'available' before it can diagnose anything. Against this emulator both waits hang, so the whole cross-service connectivity story — whether the cache subnet group's subnets, the security groups, the route tables and the transit-gateway attachment and routes actually line up — is unobservable, and so is the teardown that must release them.

Fix: whichever phase of this estate fails to advance — the CloudFormation provisioner's progression of the stack's resources to a terminal CREATE_*/DELETE_* status, and the ElastiCache cache-cluster lifecycle state machine that must leave 'creating' for 'available' (and 'deleting' for gone) deterministically and bounded. The settle must terminate well inside a client's wait while still being readable in its intermediate state.

Traces: ec2__ecs__elasticache.e2e-tgwc-ecs-elasticache-transit-gateway-connectivity-lifecycle.

## Evidence
Behavioral suite replay against the booted emulator (simparity-behavioral-aws-v1): total 1728/2267 passed (76.2%). Service ec2__ecs__elasticache: 1/2 (50%), 1 failed.

Failing check, verbatim from the report:

  #### [mismatch] ec2__ecs__elasticache.e2e-tgwc-ecs-elasticache-transit-gateway-connectivity-lifecycle
  Error: Check timed out after 60.0s

No OWNED-by line and no ALREADY-FILED line accompany this entry, so no filed issue carries its replay key.

There is no traceback and no assertion text: the check was killed before reaching any assertion, so nothing was graded. From the replayed source: GROUP = 'deploy-e2e-lifecycle', SERVICES = ['ec2', 'ecs', 'elasticache'], PHASES = ('deploy', 'solve', 'cleanup', 'destroy'), TEMPLATE = deployments/tgwc-cache-estate/template.json, and _STACK_DEADLINE_S = 1500 with the comment 'The memcached cluster dominates both ends: minutes to create, minutes to delete.' The graded trajectory (_Trajectory.OPS, first-use order) is:
  ('ecs', 'DescribeServices'), ('ec2', 'DescribeSubnets'), ('ec2', 'DescribeRouteTables'), ('elasticache', 'DescribeCacheClusters'), ('elasticache', 'DescribeCacheSubnetGroups'), ('ec2', 'DescribeSecurityGroups'), ('ec2', 'DescribeTransitGateways'), ('ec2', 'DescribeTransitGatewayAttachments'), ('ec2', 'SearchTransitGatewayRoutes')

Expected (AWS): the stack reaches a terminal CREATE_* status, the memcached cluster reaches 'available', the diagnosis fires exactly that trajectory of reads, and the destroy phase removes the estate.
Actual (emulator): no observation at all — `Check timed out after 60.0s`; the run produces neither a terminal stack status nor a settled cache cluster inside the replay window.

## Steps to Reproduce
Boot the emulator and point botocore cloudformation / ec2 / ecs / elasticache clients at it.

1. cloudformation:CreateStack with the check's deployments/tgwc-cache-estate/template.json — an estate joining an ECS service, a memcached AWS::ElastiCache::CacheCluster on a stack-created cache subnet group, security groups, route tables and a transit gateway with its VPC attachment and routes.
2. Poll cloudformation:DescribeStacks(StackName=<stack>) for a terminal create status, bounding the wait at a client-realistic ceiling (the replay's whole-check ceiling is 60 s wall clock; the check's own stack deadline is 1500 s).
   Observed: the flow is cut off at the cap with no terminal status reached and nothing graded.
   Expected: a terminal CREATE_* status.
3. Poll elasticache:DescribeCacheClusters for the stack's cluster until CacheClusterStatus == 'available'.
   Expected: it leaves 'creating' for 'available' inside the wait.
4. Run the diagnosis reads in first-use order and confirm each answers 200 with state consistent with the template: ecs:DescribeServices, ec2:DescribeSubnets, ec2:DescribeRouteTables, elasticache:DescribeCacheClusters, elasticache:DescribeCacheSubnetGroups, ec2:DescribeSecurityGroups, ec2:DescribeTransitGateways, ec2:DescribeTransitGatewayAttachments, ec2:SearchTransitGatewayRoutes.
5. cloudformation:DeleteStack and poll until the stack is gone and the cache cluster has left 'deleting'.
6. Re-replay ec2__ecs__elasticache.e2e-tgwc-ecs-elasticache-transit-gateway-connectivity-lifecycle to confirm.
