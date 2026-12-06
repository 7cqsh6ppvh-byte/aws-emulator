Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ecs.gateway-associates-and-disassociates-from-cluster ecs.ephemeral-storage-request-is-provisioned-inside-the-container
Issue-Shape-Id: com.amazonaws.ecs#AmazonEC2ContainerServiceV20141113
Issue-Key: ecs.gateway-associates-and-disassociates-from-cluster|run#37|AssertionError|assert code == "AccessDeniedException", (
Issue-Key: ecs.ephemeral-storage-request-is-provisioned-inside-the-container|_poll_until#24|Timeout|return last
Issue-Commit: 16915e9899ba0755211c74be1ace0f6b0ed78ab1

# ecs: 2 net-new causes — DescribeGateway of a deleted gateway is misclassified GatewayNotFoundException, and an ephemeralStorage Fargate probe task never reaches STOPPED

> _Note: this issue was identified against the code base at commit `16915e9899ba0755211c74be1ace0f6b0ed78ab1`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeGateway

## Description
Two net-new root causes in the ECS emulator, both grounded in surviving failing behavioral checks that the replay marked neither ALREADY FILED nor OWNED. 2 causes.

Cause 1 of 2: DescribeGateway of a gateway that does not exist (here one just deleted) is refused with GatewayNotFoundException instead of AWS's AccessDeniedException.
AWS: Smithy (com.amazonaws.ecs#AmazonEC2ContainerServiceV20141113): DescribeGateway takes gateway (@required, String) and models AccessDeniedException (httpError 403), ClientException, GatewayNotFoundException, InvalidParameterException, ServerException and UnsupportedFeatureException. For a gateway identifier that does not resolve, AWS refuses with error code AccessDeniedException and the message 'You are not authorized to perform this operation on the specified gateway, or it does not exist.' — that message is entirely FIXED text: it interpolates no part of the request and no part of state, so there is no per-run value in it. AWS deliberately conflates not-authorized with does-not-exist on this operation so a caller cannot probe for gateways it is not allowed to see. (Recorded behavior for the HTTP status: 400, which the emulator also answers, so the status itself is not the divergence here — the error code and message are.)
Emulator: after DeleteGateway succeeds and ListGateways correctly returns [], DescribeGateway on the same name is refused with error code 'GatewayNotFoundException' and message 'Gateway not found.' (its own fixed text).
Why: a client that handles AccessDeniedException as an operator-facing authorization problem — surface the role/policy, do not retry, do not create — instead takes the resource-lifecycle branch on a not-found code and may try to create a gateway it is simply not permitted to see. Error-code matching on the modeled AccessDeniedException never fires, and a caller cannot distinguish 'invisible to me' from 'absent' the way AWS forces it to.
Fix: the DescribeGateway handler's gateway-resolution/refusal path — an unresolvable gateway identifier must be refused AccessDeniedException with AWS's conflated message, not GatewayNotFoundException.
Related but NOT covering: open issue 20261126T145134Z-ecs-gateway-reads-diverge-created-and-updated-gateway.md describes this same refusal as its cause 3, but it carries only wire replay keys (ecs|DescribeGateway|4xx->4xx|$.__type and $.message) and does not carry this behavioral check's id; the replay marked this check neither ALREADY FILED nor OWNED, so it is filed here to carry that replay key. A fixer closing that issue should re-replay this check too.
Traces: failing check ecs.gateway-associates-and-disassociates-from-cluster — every earlier leg (CreateGateway ACTIVE, ListGateways, ClusterNotFoundException/'Cluster not found.' for a missing cluster, AssociateGatewayWithCluster ACTIVE, DisassociateGatewayFromCluster INACTIVE, association leaving ListGatewayClusterAssociations, DeleteGateway, empty ListGateways) passed; the check fails only on the post-delete DescribeGateway refusal.

Cause 2 of 2: a Fargate task registered with a task-level ephemeralStorage request never settles — the task never reports lastStatus STOPPED with the probe container's exit code, so the check exhausts its budget.
AWS: Smithy: EphemeralStorage.sizeInGiB is @required and documented 'The total amount, in GiB, of ephemeral storage to set for the task. The minimum supported value is 21 GiB and the maximum supported value is 200 GiB.' RegisterTaskDefinition therefore accepts sizeInGiB=21 and refuses 20 with ClientException 'EphemeralStorage size should be at least 21' (fixed text apart from the documented 21 GiB floor). Recorded behavior only for the data-plane half: a FARGATE task run from a definition requesting 50 GiB runs its container, reaches lastStatus STOPPED with the container's exitCode set by the container's own command, the measured root filesystem is larger than that of an otherwise identical task that requested no ephemeralStorage and is at least ~80% of the request, and DescribeTasks reports the task's ephemeralStorage.sizeInGiB as the requested value.
Emulator: the check does not complete within its 60 s budget. Every wait in the check is a bounded poll that returns as soon as its condition holds — _await_stopped polls DescribeTasks for lastStatus == 'STOPPED' at 10 s intervals (cap 600 s) — so the budget is spent waiting for state the emulator never reaches: the two probe tasks never report lastStatus 'STOPPED' with a container exitCode. Hypothesis: the emulator never executes the container command (so no exitCode is ever produced) and/or never advances a RunTask-created task to STOPPED, which is also the family of defect described by open issues 20261104T062603Z-ecs-containers-never-execute-no-in-container-behaviour.md and 20261105T143800Z-ecs-2-net-new-causes-containers-never-execute.md — neither carries this check's id and the replay marked this check neither ALREADY FILED nor OWNED, so it is filed here to carry that replay key.
Why: a client that runs a short-lived task and reads its result from the task lifecycle (poll DescribeTasks to STOPPED, then read containers[].exitCode / stoppedReason) waits forever and never learns the outcome; a client that sizes ephemeral storage cannot verify the request had any effect, because the task-level ephemeralStorage request is never observable either in the container or in the stopped task's DescribeTasks record.
Fix: the RunTask task-lifecycle state machine and container execution (a task must progress to STOPPED and publish per-container exitCode/reason), plus the task state record so DescribeTasks echoes the task definition's ephemeralStorage.sizeInGiB on the task.
Traces: failing check ecs.ephemeral-storage-request-is-provisioned-inside-the-container.

## Evidence
Cause 1 — failing check ecs.gateway-associates-and-disassociates-from-cluster (verdict: mismatch):
  File "check_ecs_gateway_associates_and_disassociates_from_cluster.py", line 166, in run
    assert code == "AccessDeniedException"
  AssertionError: expected a deleted gateway to read back as AccessDeniedException, got GatewayNotFoundException: 'Gateway not found.'
  Expected: error code 'AccessDeniedException', message 'You are not authorized to perform this operation on the specified gateway, or it does not exist.' (wholly fixed text — no request or state value is interpolated).
  Actual:   error code 'GatewayNotFoundException', message 'Gateway not found.'
  The preceding assertion in the same check — ListGateways(names=[gw]) == [] after DeleteGateway — passed, so the gateway really was deleted and only the refusal classification diverges.

Cause 2 — failing check ecs.ephemeral-storage-request-is-provisioned-inside-the-container (verdict: mismatch):
  Error: Check timed out after 60.0s
  The check's control-plane legs are cheap (CreateCluster, a VPC/subnet/IGW with a bounded vpc_available waiter, three RegisterTaskDefinition calls, ListTaskDefinitions); its only long waits are _await_stopped(timeout_s=600, interval_s=10) on each of two RunTask-created FARGATE tasks, which return immediately once DescribeTasks reports lastStatus 'STOPPED'. Expected: both probe tasks reach lastStatus 'STOPPED' with containers[0].exitCode set to the measured filesystem size (0 < code < 250), subject measured > control measured and >= 40 GiB for a 50 GiB request, and DescribeTasks reporting ephemeralStorage.sizeInGiB = 50 on the subject task. Actual: no STOPPED task with an exitCode is ever observed, so the check never gets past the wait.

## Steps to Reproduce
Cause 1:
1. Create an IAM role ecs.amazonaws.com can assume with AmazonECSInfrastructureRoleForGatewayHostSharedALB attached, and an ECS cluster.
2. CreateGateway(name=<gw>, infrastructureRoleArn=<role>, deletionProtection=false, configuration={hostSharedAlb:{}}).
3. AssociateGatewayWithCluster(gateway=<gw>, cluster=<cluster>), then DisassociateGatewayFromCluster, then wait for the association to leave ListGatewayClusterAssociations.
4. DeleteGateway(gateway=<gw>); confirm ListGateways(names=[<gw>]) is empty.
5. DescribeGateway(gateway=<gw>) -> expect error code 'AccessDeniedException' with message 'You are not authorized to perform this operation on the specified gateway, or it does not exist.'; the emulator answers 'GatewayNotFoundException' / 'Gateway not found.'.

Cause 2:
1. CreateCluster, and create a VPC with one public subnet, an IGW and a 0.0.0.0/0 route.
2. RegisterTaskDefinition twice with networkMode=awsvpc, requiresCompatibilities=[FARGATE], cpu=256, memory=512 and a single busybox container whose command measures `df -k /` and exits with the size in GiB — once with no ephemeralStorage (control) and once with ephemeralStorage.sizeInGiB=50 (subject).
3. RunTask each definition with launchType=FARGATE, count=1 and the awsvpc network configuration.
4. Poll DescribeTasks for each task until lastStatus == 'STOPPED' -> expect STOPPED with containers[0].exitCode carrying the measured size and ephemeralStorage.sizeInGiB = 50 on the subject task; the emulator never reports a STOPPED task with an exitCode and the check is cut at its 60 s budget.
5. Also confirm the control-plane leg: RegisterTaskDefinition with ephemeralStorage.sizeInGiB=21 is accepted and 20 is refused with ClientException 'EphemeralStorage size should be at least 21', creating no new ACTIVE revision.
