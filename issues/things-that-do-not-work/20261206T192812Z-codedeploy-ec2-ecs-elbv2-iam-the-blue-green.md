Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: codedeploy__ec2__ecs__elbv2__iam.ecs-all-at-once-blue-green-pins-primary-task-set-to-new-revision
Issue-Key: codedeploy__ec2__ecs__elbv2__iam.ecs-all-at-once-blue-green-pins-primary-task-set-to-new-revision|_await_alb_body#17|PublishedUrlRejected|url = ctx.endpoint_url(f"http://{dns_name}") + "/"
Issue-Commit: f6459f5fe7027695cd3e3389313ae7ef00b4c65e

# codedeploy__ec2__ecs__elbv2__iam: the blue/green ALB publishes DNSName as an unserved "<name>-<id>.<region>.elb.localhost:<port>" authority, so the ECS all-at-once cutover is unreachable on the wire

> _Note: this issue was identified against the code base at commit `f6459f5fe7027695cd3e3389313ae7ef00b4c65e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateLoadBalancer

## Description
Cause 1 of 1: the load balancer created for the CodeDeploy ECS blue/green scenario announces a DNS name that is neither a bare DNS hostname nor an address the emulator is reached on, so the check cannot even build a data-plane URL for the ALB and the whole all-at-once cutover is never exercised. Failing check: codedeploy__ec2__ecs__elbv2__iam.ecs-all-at-once-blue-green-pins-primary-task-set-to-new-revision.

AWS: ElasticLoadBalancingV2 CreateLoadBalancer / DescribeLoadBalancers return LoadBalancer.DNSName — Smithy documents it as "The public DNS name of the load balancer". It is a host name ONLY: no scheme, no port, no path component. The authority template AWS uses for an internet-facing application load balancer is "<lb-name>-<lb-id>.<region>.elb.amazonaws.com" (the name and id come from the request and the service's own state, the region from the endpoint); the listener's port is carried by Listener.Port, never folded into DNSName. A client resolves that host and connects to it, and a GET through the listener returns the response of the task set registered in the forwarded target group. Recorded behavior for the scenario: the ALB serves the origin task set's body before the deployment and the replacement revision's body after the all-at-once CodeDeploy deployment, with the ECS service's PRIMARY task set pinned to the new task definition revision.

Emulator: DNSName is published as a host WITH a port glued on, on a host the emulator does not serve — the replay shows endpoint_url given "http://sim2real-xsvc-alb-<id>-<id>.us-west-2.elb.localhost:43577" and the harness refusing it: "its host is not one of the emulator's own hosts; a customer of the emulator needs http(s)://127.0.0.1:<port>/<resource path>, or http(s)://<own host>:<port>/<path> on a per-resource listener" (simparity.published.PublishedUrlRejected, raised from context.endpoint_url/_published_target). Two defects in one value: (a) the authority embeds ":<port>", which DNSName never carries, and (b) the host component is a *.elb.localhost name the emulator neither resolves nor listens on, instead of an address it is actually reached on. The check therefore fails before CreateDeployment, so nothing about the cutover (traffic shift, primary task-set pinning) is observable. The per-run name, id and port values above are environment-specific and are not part of the requirement.

Why: a client that does what the AWS contract says — take DNSName, resolve it, connect on the listener's port — reaches nothing. Every ALB-fronted workflow is unverifiable against this emulator: blue/green cutover validation, pre/post-deployment smoke tests, and any health or rollback decision made from a response served through the load balancer. A port inside DNSName additionally breaks clients that parse it as a hostname (DNS lookups, Host headers, Route 53 alias targets, certificate SNI).

Fix: the ELBv2 CreateLoadBalancer handler's DNSName construction and the emulator's published-endpoint mapping for load balancers — DNSName must be a bare host the emulator actually serves (or a per-resource listener host it announces), with the port left to Listener.Port — plus the ALB listener/target-group forward path so that host serves the registered ECS task set's response.

Related open issues (none of which covers this check): 20261127T105620Z-codedeploy-ec2-ecs-elbv2-iam-an-ecs-blue.md carries this same check under a different root cause (a _poll_until TimeoutError while waiting for the origin body, i.e. the ALB not forwarding) and does not cover the published-DNSName refusal now raised before any poll; 20261123T141857Z-elbv2-4-net-new-causes-an-alb-answers.md and the several "CreateLoadBalancer publishes DNSName as an unserved ... elb.localhost:<port>" issues are filed under other service headings.

Traces: codedeploy__ec2__ecs__elbv2__iam.ecs-all-at-once-blue-green-pins-primary-task-set-to-new-revision.

## Evidence
Expected: CreateLoadBalancer returns LoadBalancer.DNSName as a bare public DNS host name (AWS template "<lb-name>-<lb-id>.<region>.elb.amazonaws.com", with name/id from the request and service state and region from the endpoint) that a client can resolve and connect to on the listener's port; a GET through the HTTP listener then returns the origin task set's body ('origin-revision') before the deployment and the replacement body ('replacement-revision') after the CodeDeployDefault.ECSAllAtOnce deployment, with the ECS PRIMARY task set pinned to the new task definition revision.

Actual: DNSName is published as a host:port authority on a host the emulator does not serve, and the harness refuses it:
  simparity.published.PublishedUrlRejected: endpoint_url was given http://sim2real-xsvc-alb-76e04183e1e1-7696832418.us-west-2.elb.localhost:43577 (published by the emulator or built by the check): its host is not one of the emulator's own hosts; a customer of the emulator needs http(s)://127.0.0.1:42285/<resource path>, or http(s)://<own host>:<port>/<path> on a per-resource listener
  (context.py endpoint_route -> _published_target)
The fixed part of the divergence is the shape of the announced value (a ":<port>" suffix, and an unserved *.elb.localhost host); the load-balancer name, hex ids, region-prefixed label and the ports 43577/42285 are per-run values.

## Steps to Reproduce
Replay check codedeploy__ec2__ecs__elbv2__iam.ecs-all-at-once-blue-green-pins-primary-task-set-to-new-revision: create a VPC with subnets and security groups (ec2), an ECS cluster and a task definition serving the body 'origin-revision', two HTTP/8080 ip-target target groups and an internet-facing application load balancer with an HTTP:80 listener forwarding to the origin target group (elbv2), and an ECS service with deploymentController CODE_DEPLOY. Then read LoadBalancer.DNSName from CreateLoadBalancer/DescribeLoadBalancers and use it as the ALB data-plane host (GET http://<DNSName>/). The returned value is "<name>-<id>.<region>.elb.localhost:<port>" — it carries a port and names a host the emulator does not serve, so the data-plane URL is rejected and codedeploy.CreateDeployment is never reached.
