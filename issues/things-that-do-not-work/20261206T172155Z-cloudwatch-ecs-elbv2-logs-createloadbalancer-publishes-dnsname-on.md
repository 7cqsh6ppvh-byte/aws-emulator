Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudwatch__ecs__elbv2__logs.alb-health-check-reflects-ecs-task-health cloudwatch__ecs__elbv2__logs.alb-request-count-metric-in-cloudwatch cloudwatch__ecs__elbv2__logs.alb-routes-traffic-only-to-healthy-ecs-targets cloudwatch__ecs__elbv2__logs.alb-security-group-mismatch-blocks-health-checks cloudwatch__ecs__elbv2__logs.alb-target-response-time-metric-in-cloudwatch cloudwatch__ecs__elbv2__logs.deploy-ecs-alb-service-stack-routes-traffic
Issue-Key: cloudwatch__ecs__elbv2__logs.alb-health-check-reflects-ecs-task-health|_http_get#22|PublishedUrlRejected|target, route = ctx.endpoint_route(url)
Issue-Key: cloudwatch__ecs__elbv2__logs.alb-request-count-metric-in-cloudwatch|_generate_http_traffic#13|PublishedUrlRejected|_url, _route = ctx.endpoint_route(f"http://{dns_name}/")
Issue-Key: cloudwatch__ecs__elbv2__logs.alb-routes-traffic-only-to-healthy-ecs-targets|_http_get#28|PublishedUrlRejected|target, route = ctx.endpoint_route(url)
Issue-Key: cloudwatch__ecs__elbv2__logs.alb-security-group-mismatch-blocks-health-checks|_http_get#19|PublishedUrlRejected|target, route = ctx.endpoint_route(url)
Issue-Key: cloudwatch__ecs__elbv2__logs.alb-target-response-time-metric-in-cloudwatch|_generate_http_traffic_with_latency#14|PublishedUrlRejected|target, route = ctx.endpoint_route(f"http://{dns_name}/")
Issue-Key: cloudwatch__ecs__elbv2__logs.deploy-ecs-alb-service-stack-routes-traffic|_http_probe#16|PublishedUrlRejected|target, route = ctx.endpoint_route(f"http://{alb_dns}/")
Issue-Commit: b99741aca46d012455e5bb97a30211cc2a10a209

# cloudwatch__ecs__elbv2__logs: CreateLoadBalancer publishes DNSName on the unserved <name>-<id>.<region>.elb.localhost authority, so no ALB data-plane check can issue a request

> _Note: this issue was identified against the code base at commit `b99741aca46d012455e5bb97a30211cc2a10a209`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateLoadBalancer

## Description
Cause 1 of 1: the Application Load Balancer's published DNSName is an address the emulator does not serve, so every check that fronts an ECS service with an ALB is refused before it can send its first HTTP request. Failing checks: cloudwatch__ecs__elbv2__logs.alb-health-check-reflects-ecs-task-health, cloudwatch__ecs__elbv2__logs.alb-request-count-metric-in-cloudwatch, cloudwatch__ecs__elbv2__logs.alb-routes-traffic-only-to-healthy-ecs-targets, cloudwatch__ecs__elbv2__logs.alb-security-group-mismatch-blocks-health-checks, cloudwatch__ecs__elbv2__logs.alb-target-response-time-metric-in-cloudwatch, cloudwatch__ecs__elbv2__logs.deploy-ecs-alb-service-stack-routes-traffic.

AWS: Smithy: elasticloadbalancingv2#LoadBalancer$DNSName — "The public DNS name of the load balancer"; LoadBalancer$Scheme documents that "The DNS name of an Internet-facing load balancer is publicly resolvable to the public IP addresses of the nodes". In AWS, DNSName is a resolvable host (<name>-<id>.<region>.elb.amazonaws.com) whose port is the listener's Port, never an authority with a port embedded in it, and a client that connects to that host on the listener port reaches the load balancer's listeners and is forwarded to the registered targets. The value is a HOST; no literal host, id or port from any one recording is part of the requirement — the requirement is that the announced address is one the emulator actually serves.

Emulator: DNSName is served as a "host:port" authority in the .localhost zone — of the form <lb-name>-<id>.<region>.elb.localhost:<port> — which is neither one of the emulator's own hosts nor a resolvable/served address. Every check that builds an endpoint from the published DNSName is refused by the harness before any traffic is sent: simparity.published.PublishedUrlRejected: endpoint_url was given http://<name>-<id>.us-west-2.elb.localhost:<port>/ (published by the emulator or built by the check): its host is not one of the emulator's own hosts; a customer of the emulator needs http(s)://127.0.0.1:<port>/<resource path>, or http(s)://<own host>:<port>/<path> on a per-resource listener. The emulator therefore announced an address other than the one it is reached on.

Why: a client that does what AWS documents — read DNSName from CreateLoadBalancer/DescribeLoadBalancers and connect to it — can never reach the load balancer. Nothing downstream of the ALB data path is observable: ECS task health does not surface as target health, the ApplicationELB RequestCount and TargetResponseTime metrics are never produced, security-group-blocked health checks cannot be distinguished from a working one, and a CloudFormation-deployed ECS+ALB stack cannot be shown to route traffic.

Fix: the ELBv2 CreateLoadBalancer handler's DNSName derivation (and the same field in DescribeLoadBalancers' serializer), plus whatever binds a per-load-balancer listener: the announced DNSName must be a host the emulator serves on the listener port, and must be a bare host, not a host:port authority.

Traces: the six check ids above, all failing with the identical PublishedUrlRejected on the ALB's published DNSName. Related open issues describe the same symptom under other service headings but do not carry these checks: 20261206T151758Z-cognito-idp-elbv2-createloadbalancer-publishes-dnsname-as-an.md, 20261123T141857Z-elbv2-4-net-new-causes-an-alb-answers.md, 20261127T234518Z-ec2-elbv2-opensearch-an-internal-scheme-alb-s.md.

## Evidence
Expected: CreateLoadBalancer/DescribeLoadBalancers return DNSName as a bare, served host (AWS form <name>-<id>.<region>.elb.amazonaws.com) that answers HTTP on the listener's Port and forwards to registered targets.
Actual: DNSName is published as <name>-<id>.<region>.elb.localhost:<port> — a host:port authority on an unserved zone. The harness refuses it before any request: 'simparity.published.PublishedUrlRejected: endpoint_url was given http://sim2real-alb-5944accb-4106719167.us-west-2.elb.localhost:38585/ (published by the emulator or built by the check): its host is not one of the emulator\'s own hosts; a customer of the emulator needs http(s)://127.0.0.1:44853/<resource path>, or http(s)://<own host>:<port>/<path> on a per-resource listener'. The same refusal appears, with per-run names and ports, in all six checks.

## Steps to Reproduce
1. CreateLoadBalancer (type application, internet-facing) with subnets and a security group.
2. CreateTargetGroup (ip targets) and CreateListener on port 80 forwarding to it.
3. Register an ECS service's task as a target.
4. Read DNSName from DescribeLoadBalancers and issue 'GET http://<DNSName>/' on the listener port.
5. The announced host is <name>-<id>.<region>.elb.localhost:<port>, which the emulator does not serve, so the request cannot be made at all.
