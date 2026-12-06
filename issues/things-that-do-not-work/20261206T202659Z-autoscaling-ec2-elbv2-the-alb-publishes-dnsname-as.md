Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: autoscaling__ec2__elbv2.alb-listener-routes-traffic-to-registered-ec2-instance autoscaling__ec2__elbv2.asg-target-group-registration-serves-http-and-feeds-back-health
Issue-Key: autoscaling__ec2__elbv2.alb-listener-routes-traffic-to-registered-ec2-instance|_fetch_body_with_retry#13|PublishedUrlRejected|_url, _route = ctx.endpoint_route(url)
Issue-Key: autoscaling__ec2__elbv2.asg-target-group-registration-serves-http-and-feeds-back-health|_http_get#24|PublishedUrlRejected|_url, _route = ctx.endpoint_route(url)
Issue-Commit: d9ca3f59b975a266a95c8fff0763cf4a6322af9e

# autoscaling__ec2__elbv2: the ALB publishes DNSName as an unserved "<name>-<id>.<region>.elb.localhost:<port>" authority, so no ASG/EC2-behind-ALB data-plane request is reachable

> _Note: this issue was identified against the code base at commit `d9ca3f59b975a266a95c8fff0763cf4a6322af9e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateLoadBalancer

## Description
Cause 1 of 1: the load balancer's published endpoint names a host the emulator does not serve, so every data-plane scenario that sends an HTTP request to an ALB listener in front of ASG/EC2 instance targets is unreachable. Failing checks: autoscaling__ec2__elbv2.alb-listener-routes-traffic-to-registered-ec2-instance and autoscaling__ec2__elbv2.asg-target-group-registration-serves-http-and-feeds-back-health.

AWS: CreateLoadBalancer/DescribeLoadBalancers return LoadBalancer.DNSName (Smithy: com.amazonaws.elasticloadbalancingv2#LoadBalancer member DNSName, "The public DNS name of the load balancer"; Scheme internet-facing means "The DNS name of an Internet-facing load balancer is publicly resolvable to the public IP addresses of the nodes"). The published value is therefore an address a client can actually connect to: a bare host name with no port, reachable on the listener's own Port, so GET http://<DNSName>/ reaches the listener and is forwarded to a registered healthy target, returning that target's response body. In an emulator the equivalent requirement is that the announced authority be one the emulator is reached on — the emulator's own host/port, or a per-resource listener on one of its own hosts.
Emulator: CreateLoadBalancer publishes a DNSName on a host that is not one of the emulator's own hosts and additionally carries a port inside the authority. The replay refuses the published endpoint before any request is sent: "simparity.published.PublishedUrlRejected: endpoint_url was given http://<lb-name>-<id>.us-west-2.elb.localhost:<port>/ (published by the emulator or built by the check): its host is not one of the emulator's own hosts; a customer of the emulator needs http(s)://127.0.0.1:<emulator port>/<resource path>, or http(s)://<own host>:<port>/<path> on a per-resource listener". Observed instances: http://sim2real-albtraf-lb-<id>-<n>.us-west-2.elb.localhost:<port>/ and http://sim2real-xsvc-lb-<id>-<n>.us-west-2.elb.localhost:<port>/ (the names, ids and ports are per-run values; the defect is the `.elb.localhost` authority with an embedded port). Consequently neither the listener forward to a registered EC2 instance target nor the target-group health feedback that follows a served request is exercised at all.
Why: a client that reads DNSName and connects to it — every ALB smoke test, health probe and application request — cannot reach the load balancer on this emulator. The announced address is not the one the emulator answers on, so the whole ASG + EC2 + ALB data path (listener forwarding, target registration, health transitions driven by real traffic) is unusable even though the control-plane calls all succeed.
Fix: the elbv2 load-balancer creation/serialization component that mints DNSName, together with the data-plane listener binding that must serve it: DNSName must be published on an address the emulator is actually reached on (its own host, or a per-resource listener host), without an embedded port in the authority, and an HTTP request to that address on the listener's Port must be forwarded to the registered healthy targets.
Traces: autoscaling__ec2__elbv2.alb-listener-routes-traffic-to-registered-ec2-instance, autoscaling__ec2__elbv2.asg-target-group-registration-serves-http-and-feeds-back-health. Related but NOT covering this service's checks (different service tokens, neither carries these replay keys): open issues 20261206T172155Z-cloudwatch-ecs-elbv2-logs-createloadbalancer-publishes-dnsname-on.md, 20261206T173848Z-cloudwatch-ec2-elbv2-createloadbalancer-publishes-dnsname-as-an.md, 20261206T151758Z-cognito-idp-elbv2-createloadbalancer-publishes-dnsname-as-an.md.

## Evidence
Behavioral replay of simparity-behavioral-aws-v1 against the emulator built from this checkout: 472/486 passed (97.1%); autoscaling__ec2__elbv2 59/61 with the two failures below.

1) [mismatch] autoscaling__ec2__elbv2.alb-listener-routes-traffic-to-registered-ec2-instance
   simparity.published.PublishedUrlRejected: endpoint_url was given http://sim2real-albtraf-lb-9c02a77002ba-1200836575.us-west-2.elb.localhost:32915/ (published by the emulator or built by the check): its host is not one of the emulator's own hosts; a customer of the emulator needs http(s)://127.0.0.1:41927/<resource path>, or http(s)://<own host>:<port>/<path> on a per-resource listener
   Expected (AWS): the ALB's DNSName is connectable; GET http://<DNSName>/ on the listener's port returns the registered, healthy EC2 instance target's response body (the check's unique marker).
   Actual (emulator): the announced authority is a `.elb.localhost` host with an embedded port that the emulator does not serve, so no request is ever sent.

2) [mismatch] autoscaling__ec2__elbv2.asg-target-group-registration-serves-http-and-feeds-back-health
   simparity.published.PublishedUrlRejected: endpoint_url was given http://sim2real-xsvc-lb-326d80304033-9605275813.us-west-2.elb.localhost:44549/ (published by the emulator or built by the check): its host is not one of the emulator's own hosts; a customer of the emulator needs http(s)://127.0.0.1:38741/<resource path>, or http(s)://<own host>:<port>/<path> on a per-resource listener
   Expected (AWS): the ALB serves HTTP at its DNSName for ASG-registered instance targets and DescribeTargetHealth then reflects that served traffic's health.
   Actual (emulator): same refusal of the published endpoint; no HTTP is served and no health feedback is observed.

(The host names, ids and ports above are per-run values; the requirement is the host class, not these literals.)

## Steps to Reproduce
1. ec2: pick the default/shared VPC subnets, create an HTTP security group, and launch (or let an ASG launch) an instance that serves a marker body on port 80.
2. elbv2.CreateTargetGroup(Protocol=HTTP, Port=80, TargetType=instance, VpcId=<vpc>) and elbv2.CreateLoadBalancer(Type=application, Scheme=internet-facing, Subnets=<two subnets>, SecurityGroups=[<sg>]).
3. elbv2.CreateListener(Protocol=HTTP, Port=80, DefaultActions=[forward -> <target group>]) and RegisterTargets with the instance id; poll DescribeTargetHealth until the target is "healthy".
4. Read LoadBalancer.DNSName from CreateLoadBalancer/DescribeLoadBalancers and issue GET http://<DNSName>/ (listener port 80).
   Expected: HTTP 200 with the target's marker body. Against the emulator the published DNSName is "<name>-<id>.<region>.elb.localhost:<port>", a host the emulator is not reached on, so the request cannot be made at all.
5. Same for the ASG-driven variant: create the ASG with TargetGroupARNs=[<target group>], wait for the launched instance to register, then request the DNSName and re-read DescribeTargetHealth.
