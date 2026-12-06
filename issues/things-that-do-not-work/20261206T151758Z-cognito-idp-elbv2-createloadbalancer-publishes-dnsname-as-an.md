Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cognito-idp__elbv2.alb-authenticate-cognito-redirects-an-unauthenticated-request-to-the-hosted-ui
Issue-Key: cognito-idp__elbv2.alb-authenticate-cognito-redirects-an-unauthenticated-request-to-the-hosted-ui|_https_request#47|PublishedUrlRejected|with socket.create_connection(ctx.endpoint_host(dns_name, 443), timeout=15) as raw:
Issue-Commit: 4c35f7be354bfee10a971aacf69b3d290ece3bca

# cognito-idp__elbv2: CreateLoadBalancer publishes DNSName as an unserved "<name>-<id>.<region>.elb.localhost:<port>" authority, so the ALB authenticate-cognito data path can never be reached

> _Note: this issue was identified against the code base at commit `4c35f7be354bfee10a971aacf69b3d290ece3bca`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateLoadBalancer

## Description
Cause 1 of 1: the Application Load Balancer's published DNSName is not an address the emulator serves, and it is a bare host:port authority rather than a DNS host name. Every data-plane assertion of the ALB authenticate-cognito scenario is therefore unreachable.

AWS: Smithy (services/service-com-amazonaws-elasticloadbalancingv2-elasticloadbalancing-v10) documents LoadBalancer$DNSName as "The public DNS name of the load balancer." Real ELBv2 returns a resolvable, served host name of the form `<lb-name>-<hash>.<region>.elb.amazonaws.com` — a host NAME only, with no embedded port, which resolves and accepts TCP on the ports of the load balancer's listeners (here an HTTPS listener on 443). A client takes DNSName verbatim, resolves it, and connects on the listener port; per the referenced AWS documentation (listener-authenticate-users) an HTTPS listener whose default action is `authenticate-cognito` with OnUnauthenticatedRequest=authenticate answers 302 to the pool's hosted-UI /oauth2/authorize, a rule with OnUnauthenticatedRequest=deny answers 401, and a rule with no authenticate action serves its fixed-response 200.

Emulator: CreateLoadBalancer/DescribeLoadBalancers report DNSName as an authority that embeds a port and uses a host the emulator does not answer on — the replay shows `sim2real-cipalb-<id>-<id>.us-west-2.elb.localhost:43431`. The harness refuses it before any byte is sent: `simparity.published.PublishedUrlRejected: endpoint_host was given sim2real-cipalb-6ee56118f0ac-9282780575.us-west-2.elb.localhost:43431 (published by the emulator or built by the check): its host is not one of the emulator's own hosts; a customer of the emulator needs an own host[:port]: the endpoint host, a documented own host or, for a loopback endpoint, a loopback address`. Two separate divergences are visible in that one value: (a) the `.elb.localhost` host is not one of the emulator's own served hosts, and (b) a port is interpolated into a field that AWS fills with a host name alone. Everything the check asserts after this — the fixed-response 200 on /open, the 302 to /oauth2/authorize carrying client_id, response_type=code, redirect_uri derived from the request's Host header, scope and state plus an AWSALBAuthNonce* cookie, the 302 for a forged AWSALBAuthSessionCookie-0, and the 401 with no nonce cookie for the deny rule — is never exercised, so the authenticate-cognito action's fidelity is entirely unverified.

Why: a client that does exactly what AWS's contract tells it to do — read DNSName and connect to it — cannot reach the load balancer at all. The port in the string makes the value unusable as a DNS name (it fails hostname resolution, TLS SNI/hostname verification against the listener certificate, and Route 53 alias/CNAME targets), and the host itself answers nowhere. Any ALB-fronted flow (hosted-UI sign-in via authenticate-cognito, access logging, health-based routing) is unreachable rather than wrong, which hides every downstream divergence behind one broken address.

Fix: the ELBv2 CreateLoadBalancer handler's DNSName derivation and the load balancer's stored state (the same value DescribeLoadBalancers serializes) must publish a host the emulator actually serves, with no embedded port, and the emulator must terminate the load balancer's listeners on that host at the listener's configured port so the authenticate-cognito action, the deny action and the fixed-response action can be exercised.

Related open issues describe the same family of published-address defects for other scenarios but do not carry this check's replay key: 20261109T153103Z-elbv2-lambda-2-net-new-causes-the-alb.md, 20261123T141857Z-elbv2-4-net-new-causes-an-alb-answers.md (DNSName published as a "host:port" authority), 20261115T034057Z-ec2-elbv2-reopens-the-alb-still-announces-an.md, 20261127T234518Z-ec2-elbv2-opensearch-an-internal-scheme-alb-s.md.

Traces: cognito-idp__elbv2.alb-authenticate-cognito-redirects-an-unauthenticated-request-to-the-hosted-ui.

## Evidence
Expected (real AWS): CreateLoadBalancer returns DNSName = `<lb-name>-<hash>.<region>.elb.amazonaws.com` — a host name with no port, resolvable and accepting TLS on the HTTPS listener's port 443. GET https://<DNSName>/open (Host: <cert CN>) -> 200 with the fixed-response body; GET / -> 302 with Location https://<domain-prefix>.auth.<region>.amazoncognito.com/oauth2/authorize?client_id=<app client id>&response_type=code&redirect_uri=https://<request Host>/oauth2/idpresponse&scope=openid+email&state=<opaque> plus a Set-Cookie AWSALBAuthNonce*; GET / with a forged AWSALBAuthSessionCookie-0 -> 302 (not the protected body); GET /deny -> 401 with no AWSALBAuthNonce cookie. (Fixed text above: the host suffix `.elb.amazonaws.com`, the path `/oauth2/authorize`, the parameter names and `response_type=code`, the cookie-name prefixes `AWSALBAuthNonce`/`AWSALBAuthSessionCookie-`, and the statuses 200/302/401. Variable parts filled from the request and state: load balancer name, region, hash, domain prefix, client id, redirect_uri built from the incoming Host header, scope, state, and the per-run nonce body.)

Actual (emulator): DNSName is published as `sim2real-cipalb-6ee56118f0ac-9282780575.us-west-2.elb.localhost:43431` — a `.elb.localhost` host the emulator serves no address for, with a port interpolated into the DNS-name field. The replay never completes a TCP connection:

  File "context.py", line 772, in endpoint_host
    self._published_target(f"{published_host}:{port}", "endpoint_host")
  File "context.py", line 724, in _published_target
    raise PublishedUrlRejected(f"{message}: {problem[1]}", problem[0], value_class(value))
  simparity.published.PublishedUrlRejected: endpoint_host was given sim2real-cipalb-6ee56118f0ac-9282780575.us-west-2.elb.localhost:43431 (published by the emulator or built by the check): its host is not one of the emulator's own hosts; a customer of the emulator needs an own host[:port]: the endpoint host, a documented own host or, for a loopback endpoint, a loopback address

The control-plane steps before it all succeeded: the imported ACM certificate reached ISSUED, the user pool domain reached ACTIVE and DescribeUserPoolDomain echoed the prefix, DescribeRules reported the authenticate-cognito action with the created pool ARN, client id, domain and OnUnauthenticatedRequest=deny, and DescribeLoadBalancers reported State.Code = active. So the load balancer is reported active while the address it announces answers nowhere. (The host label, ids and port 43431 above are this run's generated values filling the template, not requirements.)

## Steps to Reproduce
1. Create a Cognito user pool, a hosted-UI domain (prefix) and an app client with GenerateSecret, AllowedOAuthFlows=[code], AllowedOAuthFlowsUserPoolClient=true, AllowedOAuthScopes=[openid, email] and CallbackURLs=[https://<host>/oauth2/idpresponse].
2. Import a leaf certificate for <host> into ACM and wait for Status=ISSUED.
3. Create a VPC with public subnets in two AZs and a security group, then elbv2.CreateLoadBalancer(Type=application, Scheme=internet-facing).
4. elbv2.CreateListener(Protocol=HTTPS, Port=443, Certificates=[the imported cert], DefaultActions=[authenticate-cognito(OnUnauthenticatedRequest=authenticate, Order=1), fixed-response 200 (Order=2)]); add a priority-1 rule on path /deny* with authenticate-cognito(OnUnauthenticatedRequest=deny) and a priority-2 rule on /open* with only the fixed-response action.
5. Poll DescribeLoadBalancers until State.Code == active, then read DNSName from CreateLoadBalancer/DescribeLoadBalancers.
6. Observe DNSName: it is `<name>-<id>.<region>.elb.localhost:<port>` — a host the emulator does not serve, with a port embedded in the DNS-name field, instead of a served port-free host name.
7. Open a TLS connection to DNSName on port 443 with SNI/Host = <host>, trusting only the root that signed the leaf, and send GET /open, GET /, GET / with Cookie: AWSALBAuthSessionCookie-0=<forged>, and GET /deny. No connection is ever established, so the 200, the 302 to /oauth2/authorize with its derived parameters and nonce cookie, and the 401 for the deny rule are never produced.

Replay: run_behavioral_suite and re-run check cognito-idp__elbv2.alb-authenticate-cognito-redirects-an-unauthenticated-request-to-the-hosted-ui.
