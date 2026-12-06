Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudformation__elbv2.deploy-elbv2-2-duplicate-rule-priority-rejected-rolls-back-stack
Issue-Key: cloudformation__elbv2.deploy-elbv2-2-duplicate-rule-priority-rejected-rolls-back-stack|_http_get#48|PublishedUrlRejected|_url, _route = ctx.endpoint_route(url)
Issue-Commit: 7880c70584ef7e8544f1acdfb6a18c356195cbc0

# cloudformation__elbv2: the deployed stack's ALB publishes DNSName as an unserved "<name>-<id>.<region>.elb.localhost:<port>" authority, so the duplicate-rule-priority rollback scenario cannot be exercised on the data plane

> _Note: this issue was identified against the code base at commit `7880c70584ef7e8544f1acdfb6a18c356195cbc0`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateLoadBalancer

## Description
Cause 1 of 1: the DNSName published for a CloudFormation-provisioned load balancer is not an address the emulator serves, and it is an authority (host+port) instead of a DNS host name.
AWS: Smithy (ELBv2 LoadBalancer.DNSName, String) — "The public DNS name of the load balancer": a port-less host name (`<lb-name>-<id>.<region>.elb.amazonaws.com`) that resolves to the load balancer's nodes, on which the stack's listener answers; `Fn::GetAtt [LB, DNSName]` returns that host name, and a client appends the listener port itself.
Emulator: the value published is `<lb-name>-<id>.<region>.elb.localhost:<port>` — an unserved host with the port appended — so the request the check makes after the stack settles is refused before reaching the emulator: `simparity.published.PublishedUrlRejected: endpoint_url was given http://<name>-<id>.us-west-2.elb.localhost:<port>/<path> ... its host is not one of the emulator's own hosts; a customer of the emulator needs http(s)://127.0.0.1:<port>/<resource path>, or http(s)://<own host>:<port>/<path> on a per-resource listener`.
Why: a stack that deploys a load balancer and rolls back on a duplicate listener-rule priority cannot be verified at the address it advertises — the surviving configuration serves nothing at DNSName, so a client cannot tell a rolled-back stack from a working one.
Fix: the DNSName synthesis in the ELBv2 CreateLoadBalancer handler and the ELBv2 data-plane listener publishing surfaced through the CloudFormation resource's DNSName attribute.
Traces: cloudformation__elbv2.deploy-elbv2-2-duplicate-rule-priority-rejected-rolls-back-stack. Related open issues 20261127T105702Z-cloudformation-elbv2-2-net-new-causes-a-stack.md and 20261113T153150Z-cloudformation-elbv2-a-freshly-deployed-elbv2-stack-detects.md do not carry this replay key.

## Evidence
Expected: the stack's DNSName Output is a port-less served host name and `GET http://<DNSName>/hello` is answered by the listener's rule. Actual: `simparity.published.PublishedUrlRejected: endpoint_url was given http://sim2real-xsvc-e-alb-8e7e2704a77d-3107023421.us-west-2.elb.localhost:39351/hello (published by the emulator or built by the check): its host is not one of the emulator's own hosts; a customer of the emulator needs http(s)://127.0.0.1:44035/<resource path>, or http(s)://<own host>:<port>/<path> on a per-resource listener` (name/port per run).

## Steps to Reproduce
1. CreateStack with an ALB, target group, listener and two listener rules; deploy a first revision that is valid.
2. Read the stack's DNSName Output and `GET http://<DNSName>/hello`.
3. Observe the published host is `...elb.localhost:<port>` — not a host the emulator serves — so the data-plane assertion of the rollback scenario can never run.
