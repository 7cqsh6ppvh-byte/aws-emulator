Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: acm__ec2__elbv2__iam__lambda__route53.alb-https-listener-on-an-issued-certificate-gates-a-fixed-200-on-a-secret-header
Issue-Key: acm__ec2__elbv2__iam__lambda__route53.alb-https-listener-on-an-issued-certificate-gates-a-fixed-200-on-a-secret-header|_poll_https#31|TimeoutError|raise TimeoutError(f"{description}: the run budget ended first; not graded")
Issue-Commit: 0b3d41ab20c0e9cafa7ef09e70dc3e94492eb3cb

# acm__ec2__elbv2__iam__lambda__route53: an HTTPS listener whose default action is a fixed-response never answers over TLS at the ALB, so the refusal/allow gate is never served

> _Note: this issue was identified against the code base at commit `0b3d41ab20c0e9cafa7ef09e70dc3e94492eb3cb`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateListener

## Description
Cause 1 of 1: an internet-facing ALB's HTTPS listener (port 443, an ISSUED ACM certificate, a `fixed-response` default action) never answers a TLS request at the load balancer, so the listener's default refusal is never served and nothing layered on it — the certificate actually presented, the header rule's fixed 200 — can be observed.
Failing check: acm__ec2__elbv2__iam__lambda__route53.alb-https-listener-on-an-issued-certificate-gates-a-fixed-200-on-a-secret-header.

AWS: Smithy: `CreateListener` with `Protocol=HTTPS`, `Port=443`, `Certificates=[{CertificateArn}]` and `DefaultActions=[{Type: fixed-response, FixedResponseConfig: {StatusCode, ContentType, MessageBody}}]`; `FixedResponseActionConfig$StatusCode` is "The HTTP response code (2XX, 4XX, or 5XX)" (pattern `^(2|4|5)\d\d$`), `MessageBody` "The message" (max 1024), `ContentType` "The content type". AWS serves that action itself, with no target involved: every request that matches no higher-priority rule is answered with exactly the configured status, the configured `Content-Type`, and the configured body as the whole payload — here HTTP 403 with body `sim2real fixed refusal` (the status and body are the values the request configured; the requirement is that they are echoed verbatim). A request carrying the rule's `http-header` condition value instead gets that rule's fixed 200. The TLS handshake presents the listener's ACM certificate, whose subject CN and only DNS SAN are the certificate's domain name.

Emulator: no answer at all. The check's HTTPS poll retries transport and TLS errors and accepts the first `(403, b'sim2real fixed refusal')`; it never observes one and is cut by the clock: `TimeoutError: the listener answering its fixed refusal on the custom name: the run budget ended first; not graded` (raised in `_poll_https`, called at the step that performs the first HTTPS GET). Everything BEFORE this point succeeded in the emulator: the ACM certificate reached `ISSUED` after its DNS validation record was published, the load balancer reached `active`, and the zone's authoritative name servers answered the A alias with the load balancer's own addresses (the check asserts that and passed it). The divergence is confined to the HTTPS data plane: the listener accepts no request, or answers nothing the client can read, where AWS answers its own fixed 403 immediately.

Why: a client relying on AWS's behaviour uses the listener's default action as its security boundary — a fixed 403 for every request that lacks the secret header, a fixed 200 only for the one that carries it. Against this emulator the request hangs instead of being refused, so (a) a deny that AWS serves synchronously is indistinguishable from an outage, (b) the ACM certificate the listener is configured with is never presented, so nothing can verify which certificate a name is served under, and (c) no listener-rule gating on HTTPS can be exercised at all.

Fix: the ALB HTTPS data plane — the listener's TLS termination for the configured ACM certificate, and the `fixed-response` default-action handler that must answer status/content-type/body with no target lookup. The control-plane side of `CreateListener` already stores the action; what is missing is the serving path that answers on the listener's published address and port. Related open issues record the same silence of the ALB data plane for other check ids (`20261116T083232Z-elbv2-2-net-new-causes-the-alb-data.md`, `20261123T141857Z-elbv2-4-net-new-causes-an-alb-answers.md`) and the HTTPS-listener half for elbv2__s3 (`20261110T210333Z-elbv2-s3-an-alb-s-https-listener-refuses.md`); none of them carries this check.

Traces: acm__ec2__elbv2__iam__lambda__route53.alb-https-listener-on-an-issued-certificate-gates-a-fixed-200-on-a-secret-header.

## Evidence
Expected: with an internet-facing ALB, an ISSUED DNS-validated ACM certificate for the custom name, an HTTPS:443 listener whose default action is `fixed-response {StatusCode: "403", ContentType: "text/plain", MessageBody: "sim2real fixed refusal"}` and a priority-10 rule on `http-header` returning a fixed 200, an HTTPS GET of `/` with SNI = the custom name and no secret header returns `(403, b'sim2real fixed refusal')`, the served certificate's subject CN and sole DNS SAN are that name, a wrong header value gets the same 403, and the correct header value gets the rule's 200.

Actual: the HTTPS request is never answered. `TimeoutError: the listener answering its fixed refusal on the custom name: the run budget ended first; not graded` — raised from `_poll_https` (which retries transport/TLS failures for up to 300 s, bounded by the run budget) at the first HTTPS GET. The preceding legs passed inside the emulator: certificate `ISSUED`, load balancer `active`, and the authoritative name servers answered the alias as A records under the aliased name with the load balancer's addresses. (The poll ended on the run budget, so the suite labels the step "not graded"; the emulator-side fact it establishes is that no HTTPS answer was ever produced in that window.)

## Steps to Reproduce
1. In a hosted zone you control, `RequestCertificate` (DomainName = a custom name in that zone, ValidationMethod=DNS), publish the `ResourceRecord` from `DescribeCertificate.DomainValidationOptions`, and wait for `Status == ISSUED`.
2. Create an internet-facing ALB across two public subnets; wait for `DescribeLoadBalancers` `State.Code == active`.
3. `CreateListener` Protocol=HTTPS, Port=443, `Certificates=[{CertificateArn: <cert>}]`, `DefaultActions=[{Type: fixed-response, FixedResponseConfig: {StatusCode: "403", ContentType: "text/plain", MessageBody: "sim2real fixed refusal"}}]`, then `CreateRule` Priority=10 with an `http-header` condition on a secret header value and a `fixed-response` 200 action.
4. `ChangeResourceRecordSets` CREATE an A alias for the custom name to the load balancer; wait for the change to be INSYNC.
5. Open a TLS connection to the load balancer with SNI = the custom name and `GET /` with no secret header. Expect HTTP 403 with body `sim2real fixed refusal` and a certificate whose CN/DNS SAN is the custom name; observe no response at all, however long it is retried.
6. Repeat with a wrong secret-header value (expect the same 403) and with the correct value (expect the rule's fixed 200).
