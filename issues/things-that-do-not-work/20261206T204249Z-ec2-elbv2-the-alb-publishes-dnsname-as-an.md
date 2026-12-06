Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ec2__elbv2.xsvc-elbv2-3-target-security-group-ingress-revoked-health-times-out-until-reauthorized
Issue-Key: ec2__elbv2.xsvc-elbv2-3-target-security-group-ingress-revoked-health-times-out-until-reauthorized|_http#23|PublishedUrlRejected|_url, _route = ctx.endpoint_route(url)
Issue-Commit: 7880c70584ef7e8544f1acdfb6a18c356195cbc0

# ec2__elbv2: the ALB publishes DNSName as an unserved "<name>-<id>.<region>.elb.localhost:<port>" authority, so the revoked-target-security-group health differential is unreachable

> _Note: this issue was identified against the code base at commit `7880c70584ef7e8544f1acdfb6a18c356195cbc0`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateLoadBalancer

## Description
Cause 1 of 1: the published DNSName is not an address the emulator serves, and it is an authority (host+port) rather than a DNS host name.
AWS: Smithy (ELBv2 LoadBalancer.DNSName, String) — "The public DNS name of the load balancer": a port-less host name (`<lb-name>-<id>.<region>.elb.amazonaws.com`) that resolves to the load balancer's node addresses and on which the listener answers; the client appends the listener port.
Emulator: DNSName is `<lb-name>-<id>.<region>.elb.localhost:<port>`, an unserved host with the listener port glued on, so the request is refused before reaching the emulator: `simparity.published.PublishedUrlRejected: endpoint_url was given http://<name>-<id>.us-west-2.elb.localhost:<port>/serve ... its host is not one of the emulator's own hosts; a customer of the emulator needs http(s)://127.0.0.1:<port>/<resource path>, or http(s)://<own host>:<port>/<path> on a per-resource listener`.
Why: a client cannot observe the effect of revoking (and re-authorizing) the target's security-group ingress — serving traffic through the load balancer's advertised name is impossible, so the health transition driven by that revocation is invisible.
Fix: the DNSName synthesis in the ELBv2 CreateLoadBalancer handler and the ELBv2 data-plane listener publishing.
Traces: ec2__elbv2.xsvc-elbv2-3-target-security-group-ingress-revoked-health-times-out-until-reauthorized. Open issue 20261115T034057Z-ec2-elbv2-reopens-the-alb-still-announces-an.md reports the same family for a different check and does not carry this replay key.

## Evidence
Expected: `GET http://<DNSName>:<listener port>/serve` is served while the target's ingress permits the load balancer, and the target turns unhealthy after RevokeSecurityGroupIngress. Actual: `simparity.published.PublishedUrlRejected: endpoint_url was given http://sim2real-xsvc-lb-76839d202ec2-4434558403.us-west-2.elb.localhost:33687/serve (published by the emulator or built by the check): its host is not one of the emulator's own hosts; a customer of the emulator needs http(s)://127.0.0.1:34895/<resource path>, or http(s)://<own host>:<port>/<path> on a per-resource listener` (per-run name/ports).

## Steps to Reproduce
1. Launch an EC2 instance target serving HTTP, create a target group and register it; CreateLoadBalancer + CreateListener.
2. Read DNSName from DescribeLoadBalancers and `GET http://<DNSName>/serve`.
3. The published host `...elb.localhost:<port>` is not one the emulator serves, so the baseline request (and therefore the post-revocation differential) cannot be made.
