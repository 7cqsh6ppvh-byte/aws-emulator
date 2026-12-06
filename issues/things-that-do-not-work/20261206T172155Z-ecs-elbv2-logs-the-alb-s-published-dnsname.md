Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ecs__elbv2__logs.alb-unhealthy-only-target-fails-open-empty-group-returns-503 ecs__elbv2__logs.ecs-container-health-check-failure-makes-the-service-replace-the-task-and-the-alb-drop-the-old-target ecs__elbv2__logs.ecs-service-behind-alb-serves-http-request ecs__elbv2__logs.ecs-update-service-to-a-different-network-mode-rejected
Issue-Key: ecs__elbv2__logs.alb-unhealthy-only-target-fails-open-empty-group-returns-503|_http_get#30|PublishedUrlRejected|_url, _route = ctx.endpoint_route(url)
Issue-Key: ecs__elbv2__logs.ecs-container-health-check-failure-makes-the-service-replace-the-task-and-the-alb-drop-the-old-target|_http_get#24|PublishedUrlRejected|_url, _route = ctx.endpoint_route(url)
Issue-Key: ecs__elbv2__logs.ecs-service-behind-alb-serves-http-request|_http_get#25|PublishedUrlRejected|_url, _route = ctx.endpoint_route(url)
Issue-Key: ecs__elbv2__logs.ecs-update-service-to-a-different-network-mode-rejected|_http_get#25|PublishedUrlRejected|_url, _route = ctx.endpoint_route(url)
Issue-Commit: b99741aca46d012455e5bb97a30211cc2a10a209

# ecs__elbv2__logs: the ALB's published DNSName is an unserved .elb.localhost host:port authority, so every ECS-behind-ALB data-plane scenario is unreachable

> _Note: this issue was identified against the code base at commit `b99741aca46d012455e5bb97a30211cc2a10a209`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateLoadBalancer

## Description
Cause 1 of 1: the load balancer announces a DNSName the emulator does not serve, so none of the ECS-behind-ALB scenarios can send a request. Failing checks: ecs__elbv2__logs.alb-unhealthy-only-target-fails-open-empty-group-returns-503, ecs__elbv2__logs.ecs-container-health-check-failure-makes-the-service-replace-the-task-and-the-alb-drop-the-old-target, ecs__elbv2__logs.ecs-service-behind-alb-serves-http-request, ecs__elbv2__logs.ecs-update-service-to-a-different-network-mode-rejected.

AWS: Smithy: elasticloadbalancingv2#LoadBalancer$DNSName — "The public DNS name of the load balancer"; LoadBalancer$Scheme documents that the DNS name of an internet-facing load balancer resolves to the nodes' addresses. DNSName is a bare HOST (AWS form <name>-<id>.<region>.elb.amazonaws.com); the port a client uses is the listener's Port, not part of DNSName. A client connecting to that host on the listener port reaches the listener and is forwarded to healthy targets; with no healthy target in the forwarded group AWS answers HTTP 503 from the load balancer itself. No literal host, generated id or port from any one run is part of the requirement — only that the announced address is one the emulator serves.

Emulator: DNSName is published as <lb-name>-<id>.<region>.elb.localhost:<port>, a host:port authority on a zone the emulator does not serve and that is not one of its own hosts. The harness refuses the published address before any traffic is sent: simparity.published.PublishedUrlRejected: endpoint_url was given http://<name>-<id>.us-west-2.elb.localhost:<port>/ (published by the emulator or built by the check): its host is not one of the emulator's own hosts; a customer of the emulator needs http(s)://127.0.0.1:<port>/<resource path>, or http(s)://<own host>:<port>/<path> on a per-resource listener.

Why: a client that follows AWS and dials DNSName never reaches the ALB. The 503-from-an-empty-target-group and fail-open behaviours, the ALB dropping a replaced task's target after an ECS container health-check failure, a plain HTTP request served by an ECS service behind an ALB, and the UpdateService network-mode refusal seen from a live ALB-fronted service are all unobservable.

Fix: the ELBv2 CreateLoadBalancer handler's DNSName derivation and the DescribeLoadBalancers serializer, together with the per-load-balancer listener binding: publish a host the emulator actually serves, as a bare host with the listener port carried separately.

Traces: the four check ids above, each failing with the identical PublishedUrlRejected on the ALB's published DNSName. Related open issues report the same symptom but do not carry these checks: 20261206T090528Z-ecs-elbv2-logs-an-alb-whose-only-target.md, 20261123T141857Z-elbv2-4-net-new-causes-an-alb-answers.md.

## Evidence
Expected: DescribeLoadBalancers' DNSName is a bare served host; 'GET http://<DNSName>/' on the listener port reaches the ALB (200 from a healthy ECS target, 503 when the forwarded target group holds no healthy target).
Actual: DNSName is '<name>-<id>.<region>.elb.localhost:<port>'. The published address is refused: 'simparity.published.PublishedUrlRejected: endpoint_url was given http://sim2real-xsvc-lb-4480dce73447-2867436555.us-west-2.elb.localhost:38307/ (published by the emulator or built by the check): its host is not one of the emulator\'s own hosts; a customer of the emulator needs http(s)://127.0.0.1:34075/<resource path>, or http(s)://<own host>:<port>/<path> on a per-resource listener'. Identical refusal (differing only in the per-run name and port) in all four checks.

## Steps to Reproduce
1. CreateLoadBalancer (application, internet-facing), CreateTargetGroup (ip), CreateListener :80 forwarding to it.
2. CreateService on ECS with that target group in loadBalancers, wait for the task to register.
3. Read DNSName from DescribeLoadBalancers and issue 'GET http://<DNSName>/'.
4. The announced host sits on the unserved <region>.elb.localhost zone and carries an embedded port, so the request cannot be issued.
