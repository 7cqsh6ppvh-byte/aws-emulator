Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: codebuild__ecr__ecs__elbv2__logs.cicdchain-alb-body-tracks-the-latest-codebuild-image codebuild__ecr__ecs__elbv2__logs.cicdchain-unhealthy-build-rollout-rejected-and-old-bytes-still-served
Issue-Key: codebuild__ecr__ecs__elbv2__logs.cicdchain-alb-body-tracks-the-latest-codebuild-image|_http_get#2|PublishedUrlRejected|_url, _route = ctx.endpoint_route(url)
Issue-Key: codebuild__ecr__ecs__elbv2__logs.cicdchain-unhealthy-build-rollout-rejected-and-old-bytes-still-served|_http_get#2|PublishedUrlRejected|_url, _route = ctx.endpoint_route(url)
Issue-Commit: b99741aca46d012455e5bb97a30211cc2a10a209

# codebuild__ecr__ecs__elbv2__logs: the CI/CD chain's ALB announces an unserved <name>-<id>.<region>.elb.localhost:<port> DNSName, so the deployed image can never be fetched through the load balancer

> _Note: this issue was identified against the code base at commit `b99741aca46d012455e5bb97a30211cc2a10a209`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateLoadBalancer

## Description
Cause 1 of 1: the Application Load Balancer at the end of the CodeBuild -> ECR -> ECS chain publishes a DNSName the emulator does not serve, so neither CI/CD rollout scenario can read a byte from the deployed service. Failing checks: codebuild__ecr__ecs__elbv2__logs.cicdchain-alb-body-tracks-the-latest-codebuild-image, codebuild__ecr__ecs__elbv2__logs.cicdchain-unhealthy-build-rollout-rejected-and-old-bytes-still-served.

AWS: Smithy: elasticloadbalancingv2#LoadBalancer$DNSName — "The public DNS name of the load balancer"; LoadBalancer$Scheme documents the DNS name of an internet-facing load balancer resolving to its nodes. DNSName is a bare HOST (AWS form <name>-<id>.<region>.elb.amazonaws.com); the client port is the listener's Port and is not part of DNSName. Connecting to that host on the listener port reaches the listener and is forwarded to healthy targets. Only the shape of the requirement matters — the announced address must be one the emulator serves; per-run names and ports are not part of it.

Emulator: DNSName is published as <lb-name>-<id>.<region>.elb.localhost:<port> — a host:port authority on a zone the emulator does not serve. The published address is refused before any request is sent: simparity.published.PublishedUrlRejected: endpoint_url was given http://<name>-<id>.us-west-2.elb.localhost:<port>/ (published by the emulator or built by the check): its host is not one of the emulator's own hosts; a customer of the emulator needs http(s)://127.0.0.1:<port>/<resource path>, or http(s)://<own host>:<port>/<path> on a per-resource listener.

Why: a client cannot verify any rollout through the load balancer. That the served body tracks the newest CodeBuild-produced image, and that an unhealthy rollout is rejected while the previous image's bytes keep being served, are both unobservable — the ALB is unreachable at the only address it advertises.

Fix: the ELBv2 CreateLoadBalancer handler's DNSName derivation and the DescribeLoadBalancers serializer, plus the per-load-balancer listener binding: announce a served host and keep the listener port out of the DNSName value.

Traces: the two check ids above, both failing with the identical PublishedUrlRejected on the ALB's published DNSName. Related open issue 20261105T082918Z-codebuild-ecr-ecs-elbv2-logs-the-circuit-breaker.md covers a different scenario of this heading and does not carry these checks.

## Evidence
Expected: 'GET http://<DNSName>/' on the listener port returns the body served by the ECS task running the newest CodeBuild-built image.
Actual: DNSName is '<name>-<id>.<region>.elb.localhost:<port>' and is refused: 'simparity.published.PublishedUrlRejected: endpoint_url was given http://sim2real-xsvc-lb-9fb3cc48da62-6346296853.us-west-2.elb.localhost:46669/ (published by the emulator or built by the check): its host is not one of the emulator\'s own hosts; a customer of the emulator needs http(s)://127.0.0.1:38807/<resource path>, or http(s)://<own host>:<port>/<path> on a per-resource listener'. Same refusal in the second check with a different per-run name/port.

## Steps to Reproduce
1. Run a CodeBuild project that pushes an image to ECR.
2. Deploy an ECS service off that image behind an ELBv2 application load balancer with a listener and target group.
3. Read DNSName from DescribeLoadBalancers and GET 'http://<DNSName>/'.
4. The announced host is on the unserved <region>.elb.localhost zone and embeds a port, so the fetch cannot be performed.
