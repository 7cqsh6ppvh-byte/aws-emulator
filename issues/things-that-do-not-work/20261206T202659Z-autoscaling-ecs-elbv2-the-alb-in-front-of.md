Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: autoscaling__ecs__elbv2.alb-listener-forwards-request-to-ecs-task-ip
Issue-Key: autoscaling__ecs__elbv2.alb-listener-forwards-request-to-ecs-task-ip|_http_get_status#4|PublishedUrlRejected|target, route = ctx.endpoint_route(url)
Issue-Commit: d9ca3f59b975a266a95c8fff0763cf4a6322af9e

# autoscaling__ecs__elbv2: the ALB in front of an ECS ip target publishes DNSName on an unserved "<name>-<id>.<region>.elb.localhost:<port>" authority, so the listener forward is never exercised

> _Note: this issue was identified against the code base at commit `d9ca3f59b975a266a95c8fff0763cf4a6322af9e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateLoadBalancer

## Description
Cause 1 of 1: the load balancer's published endpoint names a host the emulator does not serve, so the ALB-to-ECS-task-ip forward cannot be requested. Failing check: autoscaling__ecs__elbv2.alb-listener-forwards-request-to-ecs-task-ip.

AWS: CreateLoadBalancer/DescribeLoadBalancers return LoadBalancer.DNSName (Smithy: com.amazonaws.elasticloadbalancingv2#LoadBalancer member DNSName — "The public DNS name of the load balancer"; for Scheme internet-facing the model documents that this DNS name "is publicly resolvable to the public IP addresses of the nodes"). That value is an address a client connects to: a bare host with no embedded port, reachable on the listener's own Port, and a GET http://<DNSName>/ is forwarded to the registered healthy target — here an awsvpc ECS task registered by ip — returning that task's response body. For an emulator the equivalent requirement is that the announced authority be an address the emulator is actually reached on (its own host/port, or a per-resource listener on one of its own hosts).
Emulator: the DNSName is published on a `.elb.localhost` host with a port embedded in the authority, which is not one of the emulator's own hosts. The replay refuses the published endpoint before any request is attempted: "simparity.published.PublishedUrlRejected: endpoint_url was given http://<name>-<id>-<n>.us-west-2.elb.localhost:<port>/ (published by the emulator or built by the check): its host is not one of the emulator's own hosts; a customer of the emulator needs http(s)://127.0.0.1:<emulator port>/<resource path>, or http(s)://<own host>:<port>/<path> on a per-resource listener". Observed: http://sim2real-alb-2db0387f7c5f-2637975087.us-west-2.elb.localhost:41951/ (name, id and port are per-run values; the defect is the host class and the embedded port). As a result the ALB -> ECS task ip forward is never exercised.
Why: a client that reads DNSName and connects to it cannot reach the load balancer, so an ECS service fronted by an ALB can never be validated end to end on this emulator — the control plane reports a provisioned, healthy stack while nothing is reachable.
Fix: the elbv2 load-balancer creation/serialization component that mints DNSName plus the data-plane listener binding that must serve it — publish an authority the emulator is reached on, with no port inside the host, and forward a request arriving there on the listener's Port to the registered ip targets (the ECS task's address).
Traces: autoscaling__ecs__elbv2.alb-listener-forwards-request-to-ecs-task-ip. Related but NOT covering this check (it carries no such replay key, and its cause there was recorded differently): open issue 20261110T220525Z-autoscaling-ecs-elbv2-3-net-new-causes-an.md; same symptom filed for other service tokens in 20261206T172155Z-ecs-elbv2-logs-the-alb-s-published-dnsname.md.

## Evidence
Behavioral replay of simparity-behavioral-aws-v1 against the emulator built from this checkout: 472/486 passed (97.1%); autoscaling__ecs__elbv2 32/35.

[mismatch] autoscaling__ecs__elbv2.alb-listener-forwards-request-to-ecs-task-ip
  simparity.published.PublishedUrlRejected: endpoint_url was given http://sim2real-alb-2db0387f7c5f-2637975087.us-west-2.elb.localhost:41951/ (published by the emulator or built by the check): its host is not one of the emulator's own hosts; a customer of the emulator needs http(s)://127.0.0.1:35145/<resource path>, or http(s)://<own host>:<port>/<path> on a per-resource listener
  Expected (AWS): LoadBalancer.DNSName is a connectable host; GET http://<DNSName>/ on the listener's port is forwarded to the registered awsvpc ECS task ip target and returns that task's response body.
  Actual (emulator): the announced authority is a `.elb.localhost` host with an embedded port that the emulator does not serve, so the request is refused before it is sent and the forward is never exercised.

(The host name, id and port above are per-run values; the requirement is that the published host be an address the emulator is reached on, not these literals.)

## Steps to Reproduce
1. ecs: create a cluster, register an awsvpc task definition that serves a marker body on a container port, and run/create a service with that task definition.
2. elbv2.CreateTargetGroup(Protocol=HTTP, Port=<container port>, TargetType=ip, VpcId=<vpc>); elbv2.CreateLoadBalancer(Type=application, Scheme=internet-facing, Subnets=<two subnets>, SecurityGroups=[<http sg>]); elbv2.CreateListener(Protocol=HTTP, Port=80, DefaultActions=[forward -> <target group>]).
3. Register the task's ENI private ip as a target (or wire the ECS service's loadBalancers block) and poll DescribeTargetHealth until the target is "healthy".
4. Read LoadBalancer.DNSName and issue GET http://<DNSName>/ on the listener port.
   Expected: HTTP 200 with the task's marker body. Against the emulator DNSName is "<name>-<id>.<region>.elb.localhost:<port>", a host the emulator is not reached on, so the request cannot be made.
