Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudformation__ecs__elbv2.cfn-alb-listener-rule-routes-to-ecs-service-positive cloudformation__ecs__elbv2.cfn-alb-target-group-port-mismatch-negative cloudformation__ecs__elbv2.cfn-ecs-service-without-load-balancer-config-negative cloudformation__ecs__elbv2.cfn-security-group-blocks-alb-to-ecs-traffic-negative cloudformation__ecs__elbv2.cli-cloudformation-create-stack-then-ecs-service-list-tasks cloudformation__ecs__elbv2.elbv2-listener-rule-path-based-routing-to-multiple-ecs-services-positive
Issue-Key: cloudformation__ecs__elbv2.cfn-alb-listener-rule-routes-to-ecs-service-positive|_http_get#12|PublishedUrlRejected|target, route = ctx.endpoint_route(url)
Issue-Key: cloudformation__ecs__elbv2.cfn-alb-target-group-port-mismatch-negative|_http_get#17|PublishedUrlRejected|target, route = ctx.endpoint_route(url)
Issue-Key: cloudformation__ecs__elbv2.cfn-ecs-service-without-load-balancer-config-negative|_http_get#16|PublishedUrlRejected|target, route = ctx.endpoint_route(url)
Issue-Key: cloudformation__ecs__elbv2.cfn-security-group-blocks-alb-to-ecs-traffic-negative|_http_get#12|PublishedUrlRejected|_url, _route = ctx.endpoint_route(url)
Issue-Key: cloudformation__ecs__elbv2.cli-cloudformation-create-stack-then-ecs-service-list-tasks|_http_get_status#30|PublishedUrlRejected|_url, _route = ctx.endpoint_route(url)
Issue-Key: cloudformation__ecs__elbv2.elbv2-listener-rule-path-based-routing-to-multiple-ecs-services-positive|_poll_http_body#20|PublishedUrlRejected|_url, _route = ctx.endpoint_route(url)
Issue-Commit: 7880c70584ef7e8544f1acdfb6a18c356195cbc0

# cloudformation__ecs__elbv2: the stack's ALB publishes DNSName as an unserved "<name>-<id>.<region>.elb.localhost:<port>" authority, so every CFN ECS+ALB data-plane scenario is unreachable

> _Note: this issue was identified against the code base at commit `7880c70584ef7e8544f1acdfb6a18c356195cbc0`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateLoadBalancer

## Description
Cause 1 of 1: the DNSName a CloudFormation-provisioned AWS::ElasticLoadBalancingV2::LoadBalancer publishes (and exports as a stack Output) is not an address the emulator serves, and it is an authority (host+port) rather than a DNS host name.
AWS: Smithy (ELBv2 LoadBalancer.DNSName, String) — "The public DNS name of the load balancer": a port-less host name of the shape `<lb-name>-<id>.<region>.elb.amazonaws.com`, resolvable to the load balancer's node addresses, on which the stack's listener answers and forwards to the ECS service's registered targets. `Fn::GetAtt [LoadBalancer, DNSName]` yields exactly that host name.
Emulator: the published value is `<lb-name>-<id>.<region>.elb.localhost:<port>` — a host the emulator does not serve with the listener port appended. Every request built from it is refused before reaching the emulator: `simparity.published.PublishedUrlRejected: endpoint_url was given http://<name>-<id>.us-west-2.elb.localhost:<port>/<path> ... its host is not one of the emulator's own hosts; a customer of the emulator needs http(s)://127.0.0.1:<port>/<resource path>, or http(s)://<own host>:<port>/<path> on a per-resource listener`.
Why: a template that outputs the load balancer's DNSName hands its consumers an address that cannot be reached, so neither the positive routing scenarios (listener-rule routing to an ECS service, path-based routing across services) nor the negative controls (port-mismatched target group, no loadBalancers block, security-group-blocked ALB→ECS) can be observed at all.
Fix: the DNSName synthesis in the ELBv2 CreateLoadBalancer handler plus the ELBv2 data-plane listener publishing that the CloudFormation resource surfaces as the DNSName attribute.
Traces (6 checks): cloudformation__ecs__elbv2.cfn-alb-listener-rule-routes-to-ecs-service-positive, cloudformation__ecs__elbv2.cfn-alb-target-group-port-mismatch-negative, cloudformation__ecs__elbv2.cfn-ecs-service-without-load-balancer-config-negative, cloudformation__ecs__elbv2.cfn-security-group-blocks-alb-to-ecs-traffic-negative, cloudformation__ecs__elbv2.cli-cloudformation-create-stack-then-ecs-service-list-tasks, cloudformation__ecs__elbv2.elbv2-listener-rule-path-based-routing-to-multiple-ecs-services-positive. Same root cause as already-filed 20261206T172155Z-ecs-elbv2-logs-the-alb-s-published-dnsname.md; that issue does not carry these replay keys.

## Evidence
Expected: a stack Output carrying `Fn::GetAtt [LB, DNSName]` is a port-less, resolvable host name, and `GET http://<DNSName>/<path>` is served by the ECS service behind the listener rule. Actual: `simparity.published.PublishedUrlRejected: endpoint_url was given http://sim2real-xsvc-s-alb-4a8f9df2f614-5756214285.us-west-2.elb.localhost:43445/app/ (published by the emulator or built by the check): its host is not one of the emulator's own hosts; a customer of the emulator needs http(s)://127.0.0.1:37011/<resource path>, or http(s)://<own host>:<port>/<path> on a per-resource listener`. Stack/LB names, hashes and ports are per-run values; the shape (unserved host, port glued to the name) is the defect.

## Steps to Reproduce
1. CreateStack with AWS::ECS::Cluster/TaskDefinition/Service, AWS::ElasticLoadBalancingV2::LoadBalancer/TargetGroup/Listener/ListenerRule and an Output of `Fn::GetAtt [LoadBalancer, DNSName]`.
2. Wait for CREATE_COMPLETE and read the DNSName Output.
3. `GET http://<DNSName>/app/`: the published `...elb.localhost:<port>` host is not served by the emulator, so no request reaches the ECS targets.
