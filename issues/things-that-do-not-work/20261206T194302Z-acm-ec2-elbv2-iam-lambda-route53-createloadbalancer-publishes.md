Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: acm__ec2__elbv2__iam__lambda__route53.alb-https-listener-on-an-issued-certificate-gates-a-fixed-200-on-a-secret-header
Issue-Key: acm__ec2__elbv2__iam__lambda__route53.alb-https-listener-on-an-issued-certificate-gates-a-fixed-200-on-a-secret-header|_https_get#31|PublishedUrlRejected|with socket.create_connection(ctx.endpoint_host(published_host, 443), timeout=15) as raw:
Issue-Commit: 7386f1230cfaf94ffa815b4ab0690c1c89b63b61

# acm__ec2__elbv2__iam__lambda__route53: CreateLoadBalancer publishes DNSName as an unserved "<name>-<id>.<region>.elb.localhost" authority, so the HTTPS listener's fixed-response/header-gated rule and its ACM certificate are unreachable

> _Note: this issue was identified against the code base at commit `7386f1230cfaf94ffa815b4ab0690c1c89b63b61`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateLoadBalancer

## Description
One net-new root cause, grounded in the single failing behavioral check of this service group that the suite marks neither ALREADY FILED nor OWNED.

=== Cause 1 of 1: elbv2 CreateLoadBalancer answers 200 and publishes LoadBalancer.DNSName as a host under the synthetic suffix "<lb-name>-<id>.<region>.elb.localhost" (with a port appended by the emulator's endpoint mapping), which is not an address the emulator is reached on, so no client can connect to the load balancer at the address the service itself announced. ===

Failing check ids for this cause: acm__ec2__elbv2__iam__lambda__route53.alb-https-listener-on-an-issued-certificate-gates-a-fixed-200-on-a-secret-header

AWS: Smithy (com.amazonaws.elasticloadbalancingv2, elasticloadbalancing-v10) CreateLoadBalancer returns LoadBalancers[].DNSName, documented as "The public DNS name of the load balancer", together with CanonicalHostedZoneId; DNSName is a bare host name with no port, and a client reaches the load balancer by resolving that name and connecting to a listener port (443 here). For the data plane itself the model says nothing — recorded behavior only: once DescribeLoadBalancers reports State.Code == 'active', a TCP connection to the published DNS name on the listener's port completes, TLS with SNI set to the aliased name presents the certificate named in the listener's Certificates, a request with no matching rule condition is answered with the listener's DefaultActions fixed-response (status and body exactly the configured StatusCode/MessageBody), and a request matching the priority-10 http-header condition is answered with that rule's fixed-response. The requirement for an emulator is the same contract: the published DNSName must be an address at which the emulator actually serves the load balancer (its endpoint host, a documented own host, or a loopback address for a loopback endpoint).

Emulator: the whole control plane is accepted — ACM reaches ISSUED through the DNS validation record, CreateSecurityGroup/AuthorizeSecurityGroupIngress(tcp 443) succeed, CreateLoadBalancer(Type=application, Scheme=internet-facing) returns a LoadBalancerArn, CreateListener(HTTPS:443, fixed-response 403 default) and CreateRule(Priority=10, http-header condition, fixed-response 200) are accepted and the Route 53 A alias is created — but the DNSName handed back is of the form '<lb-name>-<digits>.<region>.elb.localhost' (recorded this run as 'sim2real-albdom-e2f4902dc4f8-6616714992.us-west-2.elb.localhost', the port recorded as ':33203'; the name, the digits and the port are per-run values, the '.<region>.elb.localhost' suffix and the embedded authority form are the defect). The harness refuses that announced address before any byte is sent, verbatim: `simparity.published.PublishedUrlRejected: endpoint_host was given <name>-<id>.<region>.elb.localhost:<port> (published by the emulator or built by the check): its host is not one of the emulator's own hosts; a customer of the emulator needs an own host[:port]: the endpoint host, a documented own host or, for a loopback endpoint, a loopback address` (context.py endpoint_host -> _published_target).

Why: a client that follows the standard AWS pattern (ACM certificate, ALB HTTPS listener with a fixed-response default action and header-gated rule, Route 53 alias) is given an address it cannot use. Every downstream semantic of this composition is unobservable: TLS termination with the listener's certificate for the custom name, the default 403 refusal, the fall-through for a wrong X-Sim2real-Origin-Token value, the rule-matched 200, and acm DescribeCertificate(...).InUseBy listing the load balancer. The emulator reports a usable public DNS name while serving nothing there, so correct and broken configurations are indistinguishable.

Fix: the elbv2 CreateLoadBalancer/DescribeLoadBalancers state and serializer that mint LoadBalancer.DNSName — it must emit a host the emulator is reached on (and no embedded port), and the ALB data-plane front door must listen for the listener's protocol/port at exactly that address, so that SNI/Host selection, the certificate from the listener's Certificates and the rule/DefaultActions evaluation are reachable. The Route 53 alias path that resolves the alias to that same address belongs with it.

Related already-open issues that do NOT cover this check: 20261206T101223Z-acm-ec2-elbv2-iam-lambda-route53-an-active.md carries this same check at a LATER frame (Issue-Key ...|_poll_https#31|TimeoutError) — the published address used to be accepted and the poll then timed out; it is now refused outright at ctx.endpoint_host, which is why the suite does not mark this check OWNED. Same-family issues for other service groups (20261206T164821Z-elbv2-wafv2-reopens-the-alb-s-published-dnsname.md, 20261206T173848Z-cloudwatch-ec2-elbv2-createloadbalancer-publishes-dnsname-as-an.md, 20261206T151758Z-cognito-idp-elbv2-createloadbalancer-publishes-dnsname-as-an.md) carry neither this group's checks nor this check's replay key. The earlier fixes recorded as resolved (20261126T052231Z-elasticloadbalancing-createloadbalancer-and-describeloadbalancers-publish-a-dnsname-host.md, 20261122T170634Z-ec2-elbv2-createloadbalancer-describeloadbalancers-publish-dnsname-as-a.md) moved the published suffix from elb.amazonaws.com to elb.localhost but the host is still not one the emulator is reached on.

Traces: acm__ec2__elbv2__iam__lambda__route53.alb-https-listener-on-an-issued-certificate-gates-a-fixed-200-on-a-secret-header (verdict: mismatch).

## Evidence
Behavioral suite simparity-behavioral-aws-v1, service group acm__ec2__elbv2__iam__lambda__route53: 0/1 checks passed (1 failed, verdict `mismatch`).

Failing check: acm__ec2__elbv2__iam__lambda__route53.alb-https-listener-on-an-issued-certificate-gates-a-fixed-200-on-a-secret-header

  File "context.py", line 772, in endpoint_host
      self._published_target(f"{published_host}:{port}", "endpoint_host")
  File "context.py", line 724, in _published_target
      raise PublishedUrlRejected(f"{message}: {problem[1]}", problem[0], value_class(value))
  simparity.published.PublishedUrlRejected: endpoint_host was given sim2real-albdom-e2f4902dc4f8-6616714992.us-west-2.elb.localhost:33203 (published by the emulator or built by the check): its host is not one of the emulator's own hosts; a customer of the emulator needs an own host[:port]: the endpoint host, a documented own host or, for a loopback endpoint, a loopback address

The rejected value came straight from the emulator: lb_arn, lb_host, lb_zone = lb["LoadBalancerArn"], lb["DNSName"], lb["CanonicalHostedZoneId"] (check line 1854 of the report listing), and the same lb_host was then used as the AliasTarget.DNSName of the Route 53 A alias.

Expected (AWS / recorded): CreateLoadBalancer publishes a bare public DNS host for the load balancer, and a client that resolves it and connects on the listener port 443 with SNI = <label>.<apex> gets
  - a TLS handshake presenting the listener's ACM certificate for that name,
  - HTTP 403 with body exactly the configured MessageBody ('sim2real fixed refusal', ContentType text/plain) for a request with no matching rule condition and for a wrong X-Sim2real-Origin-Token value,
  - HTTP 200 with the rule's configured MessageBody for the correct X-Sim2real-Origin-Token value,
  - acm DescribeCertificate(<cert arn>).Certificate.InUseBy == [<load balancer ARN>].

Actual (emulator): DNSName is '<lb-name>-<digits>.<region>.elb.localhost' and the connection target it yields ('<that host>:<port>') is not an address the emulator serves, so the connection is never attempted and none of the above is exercised. Fixed text of the requirement: DNSName must be a host the emulator is reached on, carrying no embedded port. Per-run values in the quoted strings (the generated load-balancer name 'sim2real-albdom-e2f4902dc4f8', the id digits '6616714992', the region token and the port 33203) are environment values, not part of the requirement.

## Steps to Reproduce
1. Boot the emulator built from this checkout and replay acm__ec2__elbv2__iam__lambda__route53.alb-https-listener-on-an-issued-certificate-gates-a-fixed-200-on-a-secret-header.
2. route53: pick/create a public hosted zone; note its apex.
3. acm: RequestCertificate for <label>.<apex> with ValidationMethod=DNS, UPSERT the DomainValidationOptions ResourceRecord into the zone, wait for Status == ISSUED.
4. ec2: CreateSecurityGroup in the VPC + AuthorizeSecurityGroupIngress for TCP 443 from the client CIDR.
5. elbv2: CreateLoadBalancer(Name=<n>, Subnets=[two subnets], SecurityGroups=[sg], Scheme='internet-facing', Type='application', IpAddressType='ipv4').
6. Read LoadBalancers[0].DNSName from the response. Observe it is '<n>-<digits>.<region>.elb.localhost' — a host the emulator does not serve (the harness refuses it with PublishedUrlRejected: "its host is not one of the emulator's own hosts"). Expected: a host the emulator is reached on, with no embedded port.
7. elbv2: CreateListener(Protocol='HTTPS', Port=443, Certificates=[{CertificateArn:<cert>}], DefaultActions=[{Type:'fixed-response', FixedResponseConfig:{StatusCode:'403', ContentType:'text/plain', MessageBody:'sim2real fixed refusal'}}]) and CreateRule(Priority=10, Conditions=[{Field:'http-header', HttpHeaderConfig:{HttpHeaderName:'X-Sim2real-Origin-Token', Values:[<secret>]}}], Actions=[{Type:'fixed-response', FixedResponseConfig:{StatusCode:'200', ContentType:'text/plain', MessageBody:<marker>}}]).
8. route53: CREATE an A alias for <label>.<apex> targeting {HostedZoneId:<CanonicalHostedZoneId>, DNSName:<lb DNSName>}; wait INSYNC; poll DescribeLoadBalancers until State.Code == 'active'.
9. Connect TCP to the published DNSName on 443, wrap in TLS with server_hostname=<label>.<apex>, and send GET / with Host: <label>.<apex>. Expected: the certificate for <label>.<apex> and the 403/200 answers above. Actual: the published address is not one the emulator is reached on, so nothing can be sent.
