Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: codedeploy__ec2__ecs__elbv2__iam.ecs-all-at-once-blue-green-pins-primary-task-set-to-new-revision
Issue-Key: codedeploy__ec2__ecs__elbv2__iam.ecs-all-at-once-blue-green-pins-primary-task-set-to-new-revision|_poll_until#17|TimeoutError|raise TimeoutError(f"{description}: the run budget ended first; not graded")
Issue-Commit: 218b7cc94d822c7e3dcca44975848e243a26449c

# codedeploy__ec2__ecs__elbv2__iam: the ECS blue/green ALB never serves the origin revision's body at the address it publishes, so the all-at-once primary-task-set cutover reaches no verdict

> _Note: this issue was identified against the code base at commit `218b7cc94d822c7e3dcca44975848e243a26449c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateDeployment

## Description
One net-new root cause, grounded in the failing behavioral check of the `codedeploy__ec2__ecs__elbv2__iam` suite. NOTE: open issue 20261206T192812Z-codedeploy-ec2-ecs-elbv2-iam-the-blue-green.md reports that the blue/green ALB published DNSName as an unserved `<name>-<id>.<region>.elb.localhost:<port>` authority; the emulator now publishes a loopback authority it does serve (`127.0.0.1:<port>`), the failure has moved to "the served address answers nothing", and that issue does not carry this check's replay key.

Cause 1 of 1: an ECS service fronted by an ELBv2 target group never serves its task's response at the load balancer's published address, so the CodeDeploy ECS blue/green cutover can never be observed.

AWS: Smithy `LoadBalancer.DNSName` is "The public DNS name of the load balancer"; once the listener and target group are created and the ECS service's tasks are registered and healthy, a `GET http://<DNSName>/` returns the running task's response body. On that baseline, CodeDeploy's ECS blue/green `CreateDeployment` with an all-at-once traffic-shifting configuration creates a replacement task set, shifts 100% of the listener's traffic to it, and settles the deployment to `Succeeded` (DeploymentStatus: Created | Queued | InProgress | Baking | Succeeded | Failed | Stopped | Ready), after which ECS reports the replacement task set as the service's PRIMARY task set and the load balancer serves the replacement revision's body instead of the origin revision's.

Emulator: the baseline is never reached. The check's poll for the ORIGIN revision's body at the load balancer's own published address runs until the run budget is exhausted and raises `TimeoutError: ALB at '127.0.0.1:36805' serving body 'origin-revision': the run budget ended first; not graded` — i.e. the ALB at the address CreateLoadBalancer published accepted the registration and reported the deployment stack set up, but never answered with the origin task's body, so the deployment itself (traffic shift, primary task set, status) is never exercised. Hypothesis: the ECS task behind the service never becomes a serving target of the ELBv2 target group, so the load-balancer socket the emulator opens has nothing to forward to.

Why: a client cannot use the emulator to exercise a blue/green cutover at all. The control plane reports a service and a deployment, but no request ever reaches a revision, so neither "the origin revision serves before the deployment" nor "the replacement revision serves and becomes PRIMARY after it" can be relied on; a caller waiting for either body waits forever.

Fix: the ECS→ELBv2 target registration and health path that makes a service's task the thing the load balancer forwards to, and the ELBv2 data-plane listener that serves it — the CodeDeploy ECS blue/green traffic-shift handling cannot be reached until a registered task is served at the published address.

Traces: codedeploy__ec2__ecs__elbv2__iam.ecs-all-at-once-blue-green-pins-primary-task-set-to-new-revision.

## Evidence
Expected: `GET http://<published DNSName>/` returns HTTP 200 with the origin revision's body (the check's `origin-revision` marker) once the ECS service's task is a healthy target; then, after an all-at-once ECS blue/green CreateDeployment, the same GET returns the replacement revision's body and DescribeServices/DescribeTaskSets report the replacement task set with status PRIMARY and the deployment `Succeeded`.

Actual: `TimeoutError: ALB at '127.0.0.1:36805' serving body 'origin-revision': the run budget ended first; not graded` — the published address never answers with any revision's body, so the deployment's traffic shift and primary-task-set pinning are never exercised. The host:port is a per-run value; the requirement is that the published address serves the registered task's response.

## Steps to Reproduce
1. Create a VPC with two subnets, a security group, an ALB with a listener and two target groups (blue/green), and the CodeDeploy/ECS IAM roles.
2. RegisterTaskDefinition for the origin revision, CreateService (launch type with a loadBalancers block pointing at the blue target group) and wait for the service to be stable.
3. GET the load balancer's published DNSName: observe no response carrying the origin revision's body is ever served (the poll runs out).
4. Consequently CreateDeployment (ECS blue/green, all-at-once) cannot be graded: the replacement revision's body and the PRIMARY task set are never observable.
