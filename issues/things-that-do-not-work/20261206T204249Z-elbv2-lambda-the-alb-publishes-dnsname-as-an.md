Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: elbv2__lambda.lambda-target-event-base64-encodes-bodies-by-content-type elbv2__lambda.xsvc-elbv2-3-lambda-health-check-500-and-raise-mark-only-those-targets-unhealthy
Issue-Key: elbv2__lambda.lambda-target-event-base64-encodes-bodies-by-content-type|_http#11|PublishedUrlRejected|_url, _route = ctx.endpoint_route(url)
Issue-Key: elbv2__lambda.xsvc-elbv2-3-lambda-health-check-500-and-raise-mark-only-those-targets-unhealthy|_http#33|PublishedUrlRejected|_url, _route = ctx.endpoint_route(url)
Issue-Commit: 7880c70584ef7e8544f1acdfb6a18c356195cbc0

# elbv2__lambda: the ALB publishes DNSName as an unserved "<name>-<id>.<region>.elb.localhost:<port>" authority, so Lambda-target event encoding and per-target health are never exercised

> _Note: this issue was identified against the code base at commit `7880c70584ef7e8544f1acdfb6a18c356195cbc0`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateLoadBalancer

## Description
Cause 1 of 1: the published DNSName is not an address the emulator serves, and it is an authority (host+port) rather than a DNS host name.
AWS: Smithy (ELBv2 LoadBalancer.DNSName, String) — "The public DNS name of the load balancer": a port-less host name (`<lb-name>-<id>.<region>.elb.amazonaws.com`) resolving to the load balancer's nodes, on which the listener answers and forwards to a `lambda`-type target group, invoking the function with the ALB request event (body base64-encoded according to content type).
Emulator: DNSName is published as `<lb-name>-<id>.<region>.elb.localhost:<port>` — an unserved host with the listener port appended — so the client request is refused before reaching the emulator: `simparity.published.PublishedUrlRejected: endpoint_url was given http://<name>-<id>.us-west-2.elb.localhost:<port>/ ... its host is not one of the emulator's own hosts; a customer of the emulator needs http(s)://127.0.0.1:<port>/<resource path>, or http(s)://<own host>:<port>/<path> on a per-resource listener`.
Why: a client cannot drive a Lambda target through the load balancer at the name AWS advertises, so neither the isBase64Encoded/body contract of the ALB→Lambda event nor per-target health marking from a failing Lambda health check can be observed.
Fix: the DNSName synthesis in the ELBv2 CreateLoadBalancer handler and the ELBv2 data-plane listener publishing.
Traces: elbv2__lambda.lambda-target-event-base64-encodes-bodies-by-content-type, elbv2__lambda.xsvc-elbv2-3-lambda-health-check-500-and-raise-mark-only-those-targets-unhealthy. Open issues 20261109T153103Z-elbv2-lambda-2-net-new-causes-the-alb.md and 20261114T003845Z-elbv2-lambda-an-application-load-balancer-with-a.md describe the same family for other checks and do not carry these replay keys.

## Evidence
Expected: `POST http://<DNSName>:<listener port>/` invokes the registered Lambda target and the function sees `isBase64Encoded` set per content type; a Lambda health check returning 500 marks only that target unhealthy. Actual: `simparity.published.PublishedUrlRejected: endpoint_url was given http://<name>-<id>.us-west-2.elb.localhost:<port>/ (published by the emulator or built by the check): its host is not one of the emulator's own hosts; a customer of the emulator needs http(s)://127.0.0.1:<port>/<resource path>, or http(s)://<own host>:<port>/<path> on a per-resource listener` — refused before any invocation (per-run names/ports).

## Steps to Reproduce
1. CreateFunction, CreateTargetGroup(TargetType=lambda), RegisterTargets with the function ARN, CreateLoadBalancer + CreateListener forwarding to it.
2. Read DNSName and send a request to `http://<DNSName>/` with a text and a binary content type.
3. The published host `...elb.localhost:<port>` is not served by the emulator, so the function is never invoked through the load balancer.
