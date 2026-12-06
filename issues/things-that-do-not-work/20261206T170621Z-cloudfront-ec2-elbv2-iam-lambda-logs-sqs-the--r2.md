Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudfront__ec2__elbv2__iam__lambda__logs__sqs.alb-lambda-target-sees-viewer-headers-and-cache-hit-skips-invocation
Issue-Key: cloudfront__ec2__elbv2__iam__lambda__logs__sqs.alb-lambda-target-sees-viewer-headers-and-cache-hit-skips-invocation|_get#64|PublishedUrlRejected|target, route = ctx.endpoint_route(url)
Issue-Commit: aab79f2c97be2a468af0fe1ebf562cb983288037

# cloudfront__ec2__elbv2__iam__lambda__logs__sqs: the ALB publishes DNSName as an unserved "<name>-<id>.<region>.elb.localhost:<port>" authority, so the CloudFront-over-ALB viewer-header / cache-hit scenario is never exercised

> _Note: this issue was identified against the code base at commit `aab79f2c97be2a468af0fe1ebf562cb983288037`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateLoadBalancer

## Description
One net-new root cause under the service heading cloudfront__ec2__elbv2__iam__lambda__logs__sqs. This failing check was reported by the replay suite WITHOUT an owning issue and WITHOUT an unimplemented-stub attribution, so it is filed here.

Cause 1 of 1: an Application Load Balancer created by the emulator announces a DNSName that is not an address the emulator serves, so every consumer of that announced address — including a CloudFront distribution that uses the ALB as its custom origin — is unreachable, and the check is refused by its own egress guard before any viewer-header or cache-hit behavior can be observed.

AWS: Smithy (com.amazonaws.elasticloadbalancingv2) models LoadBalancer.DNSName documented as "The public DNS name of the load balancer." On AWS that member is a resolvable host NAME only — of the documented form <name>-<id>.<region>.elb.amazonaws.com — never a "host:port" authority, and the load balancer answers HTTP/HTTPS on its LISTENER ports (here 80) at that name. The requirement is therefore: DNSName is an address a client can resolve and connect to, and the listener port is the port it is reached on; the name/id/port values themselves are per-run and are not part of the requirement. For an emulator the same requirement means the announced authority must be one of the emulator's own served hosts (recorded behavior: the harness accepts http(s)://<emulator host>:<emulator port>/<path>, or an own host on a per-resource listener).

Emulator: verdict `mismatch`. The check's published-URL guard refused the address the emulator handed it: `simparity.published.PublishedUrlRejected: endpoint_url was given http://sim2real-xsvc-fa65b0aecd29-1859098963.us-west-2.elb.localhost:44897/sim2real/m3b629784b0d3 (published by the emulator or built by the check): its host is not one of the emulator's own hosts; a customer of the emulator needs http(s)://127.0.0.1:34137/<resource path>, or http(s)://<own host>:<port>/<path> on a per-resource listener`. So the ALB was announced on the host `sim2real-xsvc-<id>-<id>.us-west-2.elb.localhost` and on a port (44897) that is not the port the emulator is reached on (34137). Nothing downstream was graded: neither the CloudFront-Viewer-Address / CloudFront-Viewer-Country forwarding, the X-Origin-Secret origin lock, the direct-request denial body, nor the cache-hit-skips-Lambda-invocation differential.

Why: a client that reads DNSName from CreateLoadBalancer/DescribeLoadBalancers and then connects to it — exactly what every ALB consumer does, and what CloudFront does when the ALB is configured as a custom origin DomainName — gets a name that resolves to nothing and a port nothing listens on. The whole ALB data plane, and everything layered on it, is unreachable even though the control plane answers 200 and reports the load balancer `active`.

Fix: the elbv2 service crate's load-balancer state/serializer that mints and publishes DNSName (the CreateLoadBalancer handler and the DescribeLoadBalancers projection of it) must announce an authority the emulator actually serves on, and the listener port recorded for the load balancer must be the port that authority is reached on, so a client that follows the announced address reaches the ALB.

ALREADY-OPEN, NOT ATTRIBUTED TO THIS CHECK: several open issues describe the same unserved-DNSName family for SIBLING checks — 20261206T151758Z-cognito-idp-elbv2-createloadbalancer-publishes-dnsname-as-an.md, 20261123T141857Z-elbv2-4-net-new-causes-an-alb-answers.md, 20261109T153103Z-elbv2-lambda-2-net-new-causes-the-alb.md, 20261115T034057Z-ec2-elbv2-reopens-the-alb-still-announces-an.md and 20261127T234518Z-ec2-elbv2-opensearch-an-internal-scheme-alb-s.md. None of them carries this check's replay key, so it is filed here against its own signature; a fixer closing this cause should close those together.

Traces: cloudfront__ec2__elbv2__iam__lambda__logs__sqs.alb-lambda-target-sees-viewer-headers-and-cache-hit-skips-invocation

## Evidence
Cause 1 — cloudfront__ec2__elbv2__iam__lambda__logs__sqs.alb-lambda-target-sees-viewer-headers-and-cache-hit-skips-invocation

Setup (per the check): a VPC with subnets; an internet-facing Application Load Balancer with an HTTP:80 listener forwarding to a `lambda`-type target group whose target is a function that echoes the request headers; an IAM role for the function; a CloudFront distribution with the ALB as a custom origin, a custom origin-request policy naming CloudFront-Viewer-Address and CloudFront-Viewer-Country, and an X-Origin-Secret custom origin header; the ALB's default action returns the body `sim2real-direct-request-denied` for a request that does not carry the secret.

Expected (AWS): the load balancer's DNSName is a resolvable public DNS name (<name>-<id>.<region>.elb.amazonaws.com) that serves HTTP on the listener's port 80, so a request issued to it reaches the Lambda target; the edge request through CloudFront arrives at the ALB carrying the CloudFront-Viewer-* headers and the origin secret; a second identical edge request is served from the cache and does NOT invoke the Lambda again; a request made directly to the ALB without the secret gets the fixed-response denial body.

Actual (emulator): verdict mismatch. The run never issued an HTTP request at all — the published-URL guard refused the announced address first:
  simparity.published.PublishedUrlRejected: endpoint_url was given http://sim2real-xsvc-fa65b0aecd29-1859098963.us-west-2.elb.localhost:44897/sim2real/m3b629784b0d3 (published by the emulator or built by the check): its host is not one of the emulator's own hosts; a customer of the emulator needs http(s)://127.0.0.1:34137/<resource path>, or http(s)://<own host>:<port>/<path> on a per-resource listener
(raised at context.py:724 from context.py:708 `_published_target(url, "endpoint_url")`).

What this establishes and does not: it establishes that the address the emulator announces for the load balancer is NOT an address the emulator is reached on — the host carries an `.elb.localhost` suffix and a port (44897) distinct from the emulator's own (34137). It does not say anything about the viewer-header forwarding or the cache-hit behavior, which were never reached. The generated load-balancer name, the numeric suffix, the two port numbers and the marker path are per-run values and are not part of the requirement; that DNSName is a served, resolvable address reached on the listener port is.

## Steps to Reproduce
1. Boot the emulator and note the host:port it is reached on.
2. ec2:CreateVpc + ec2:CreateSubnet in two AZs; ec2:CreateSecurityGroup allowing TCP 80.
3. elasticloadbalancingv2:CreateLoadBalancer(Name=<lb>, Scheme='internet-facing', Type='application', Subnets=[...], SecurityGroups=[...]).
4. Read LoadBalancers[0].DNSName from the response (and again from elasticloadbalancingv2:DescribeLoadBalancers).
   Expect: a bare resolvable host NAME with no port component, which serves HTTP on the listener port created in step 6, and — for an emulator — an authority the emulator is actually reached on.
   Observe: `sim2real-xsvc-<id>-<id>.us-west-2.elb.localhost:44897` — a host:port authority on an `.elb.localhost` host, on a port other than the emulator's own (127.0.0.1:34137).
5. elasticloadbalancingv2:CreateTargetGroup(TargetType='lambda') + RegisterTargets with a Lambda function ARN (lambda:AddPermission for elasticloadbalancing.amazonaws.com).
6. elasticloadbalancingv2:CreateListener(Protocol='HTTP', Port=80) forwarding to that target group, with a default fixed-response action for requests lacking the X-Origin-Secret header.
7. HTTP GET http://<DNSName>/<path>. Expect the Lambda target's echo response. Observe: the address cannot be used — the harness refuses it as not one of the emulator's own hosts, and no connection is attempted.
8. Once (7) works: cloudfront:CreateDistribution with that DNSName as the custom origin DomainName and an origin-request policy naming CloudFront-Viewer-Address / CloudFront-Viewer-Country; GET the edge twice and assert the first invocation sees both viewer headers and the second is a cache hit with no new invocation; GET the ALB directly without the secret and assert the body `sim2real-direct-request-denied`.
Replay the check id in trace_ids to confirm a fix.
