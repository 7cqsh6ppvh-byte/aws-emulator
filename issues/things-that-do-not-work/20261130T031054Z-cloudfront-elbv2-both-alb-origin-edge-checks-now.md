Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudfront__elbv2.xsvc-cloudfront-2-alb-origin-protocol-policy-mismatch-rejected cloudfront__elbv2.xsvc-cloudfront-2-alb-origin-secret-header-direct-request-forbidden
Issue-Key: cloudfront__elbv2.xsvc-cloudfront-2-alb-origin-protocol-policy-mismatch-rejected|_poll_until#15|Timeout|time.sleep(interval_s)
Issue-Key: cloudfront__elbv2.xsvc-cloudfront-2-alb-origin-secret-header-direct-request-forbidden|_poll_until#18|Timeout|time.sleep(interval_s)
Issue-Commit: 5f511ef989be10db71fb9db814638d3a1215c6af

# cloudfront__elbv2: both ALB-origin edge checks now consume their whole per-check budget — the distribution's published edge address still answers no viewer GET

> _Note: this issue was identified against the code base at commit `5f511ef989be10db71fb9db814638d3a1215c6af`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateDistribution

## Description
Cause 1 of 1: a CloudFront distribution whose origin is an Application Load Balancer never answers a viewer request at the address it publishes, so every poll for a response through the edge runs until the per-check budget is exhausted and neither ALB-origin contract is ever graded. Failing checks: cloudfront__elbv2.xsvc-cloudfront-2-alb-origin-protocol-policy-mismatch-rejected, cloudfront__elbv2.xsvc-cloudfront-2-alb-origin-secret-header-direct-request-forbidden.

NOTE — related but not covering: open issue 20261125T174119Z-cloudfront-elbv2-the-alb-origin-distribution-publishes-an.md carries these same two check ids, but its recorded failure mode is the harness refusing the published <id>.cloudfront.net host with 'DATAPLANE_UNIMPLEMENTED'. In this replay neither check reaches that refusal any more: both are killed at the 60 s per-check cap with no assertion ever evaluated, so the observed divergence is a different (and still unfixed) form of the edge being unserved and is filed here rather than assumed covered.

AWS: Smithy (services/service-com-amazonaws-cloudfront-cloudfront2020-05-31) documents Distribution$DomainName as "The distribution's CloudFront domain name. For example: d111111abcdef8.cloudfront.net" — the address the edge serves viewers on. The rest is recorded behavior only: once GetDistribution reports Status 'Deployed', a viewer GET to that domain is answered by the edge after it fetches from the custom origin. For an HTTP-only ALB, an origin with OriginProtocolPolicy http-only (and match-viewer over an HTTP viewer) is answered 200 with the ALB listener's fixed-response body, while https-only (and match-viewer over an HTTPS viewer) cannot open the origin connection and the edge answers its origin-unreachable status (504 here, with the origin's body absent). With Origins[].CustomHeaders set, the edge adds that secret header so an ALB listener rule conditioned on it answers 200 through the distribution, while a request sent straight to the ALB DNS name without the header — or with a wrong value — gets the listener default's 403 and its body, and the same direct request with the right value gets the rule's 200. Each of those is a status/body pair; the header name, secret value and body markers are per-run values supplied by the request, not part of the contract.

Emulator: neither check produces any of those responses. Both are terminated by the suite with 'Error: Check timed out after 60.0s' while still inside the bounded poll for a response through the edge (the check's own waits are 600 s for the ALB to go active, 900 s for Status 'Deployed' and 300 s for the first 200 through the distribution, all far above the cap). No status, no body and no refusal is ever obtained from the published edge address, so not one beat of either scenario reaches a verdict.

Why: a client that fronts an ALB with CloudFront cannot verify the two boundaries it relies on — that OriginProtocolPolicy decides which origin port is dialled and that a mismatch is refused at the edge rather than leaking the origin's body, and that a secret origin header, not CloudFront's network position, is what locks the ALB. Against the emulator these scenarios never terminate at all, which is worse than a wrong answer: an integration test built on them hangs instead of failing.

Fix: the CloudFront distribution's state/serializer that mints the published DomainName together with the edge listener that address must name, and the viewer pipeline that fetches from a CustomOriginConfig ALB origin on it (origin-port selection from OriginProtocolPolicy, CustomHeaders injection, and the origin-unreachable status mapping with CustomErrorResponses/ErrorCachingMinTTL honoured).

Traces: cloudfront__elbv2.xsvc-cloudfront-2-alb-origin-protocol-policy-mismatch-rejected (beats: 200 through the http-only origin, 504 for https-only, 200 for match-viewer over HTTP, 504 for match-viewer over HTTPS); cloudfront__elbv2.xsvc-cloudfront-2-alb-origin-secret-header-direct-request-forbidden (beats: 200 through the edge, 403 direct with no header, 403 direct with a wrong header, 200 direct with the right header).

## Evidence
Expected (cloudfront__elbv2.xsvc-cloudfront-2-alb-origin-protocol-policy-mismatch-rejected): after CreateDistribution returns and GetDistribution reports Status 'Deployed', GET https://<published DomainName>/plain/a -> 200 with the ALB listener's fixed-response body; GET https://<published DomainName>/tls/a (https-only origin on an HTTP-only ALB) -> 504 and the origin body absent; GET http://<published DomainName>/mv/a -> 200 with that body; GET https://<published DomainName>/mv/a -> 504 and the body absent.

Expected (cloudfront__elbv2.xsvc-cloudfront-2-alb-origin-secret-header-direct-request-forbidden): GET through the published DomainName -> 200 with the rule's body; GET http://<ALB DNSName>/sim2real/resource with no secret header -> 403 with the listener default's body; the same with a wrong header value -> 403; the same with the right value -> 200 with the rule's body.

Actual, both checks:
  Error: Check timed out after 60.0s
No HTTP response is ever obtained from the published edge address; the check is killed inside its bounded wait, so none of the asserted (status, body) pairs is produced. The 60 s figure is the suite's per-check cap and the only observable; the ALB DNS name, distribution id/domain, secret value and body markers are per-run values.

## Steps to Reproduce
1. git_clone, then run_behavioral_suite.
2. Look under '### cloudfront__elbv2': both checks fail with 'Error: Check timed out after 60.0s'.
3. Manually: create a VPC with two public subnets and a security group admitting tcp/80 from the com.amazonaws.global.cloudfront.origin-facing prefix list; CreateLoadBalancer (internet-facing, application) and CreateListener Protocol=HTTP Port=80 with a fixed-response default action carrying a marker body.
4. CreateDistribution with that ALB DNSName as a CustomOriginConfig origin (OriginProtocolPolicy http-only; for the second scenario also Origins[].CustomHeaders with a secret header, and a listener rule conditioned on that header returning 200).
5. Poll GetDistribution until Status == 'Deployed', then GET https://<Distribution.DomainName>/<path>.
6. Observe that no response is ever served from that address, so the poll runs to the deadline and the scenario never reaches any of its asserted statuses.
