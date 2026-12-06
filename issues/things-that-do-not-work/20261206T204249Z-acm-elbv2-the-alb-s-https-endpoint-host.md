Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: acm__elbv2.acm-alb-https-listener-serves-the-imported-certificate acm__elbv2.live-listener-certificate-rotation-swaps-the-presented-leaf-with-no-dropped-request
Issue-Key: acm__elbv2.acm-alb-https-listener-serves-the-imported-certificate|_https_get#30|PublishedUrlRejected|with socket.create_connection(ctx.endpoint_host(dns_name, 443), timeout=15) as raw:
Issue-Key: acm__elbv2.live-listener-certificate-rotation-swaps-the-presented-leaf-with-no-dropped-request|run#21|PublishedUrlRejected|lb_address = ctx.endpoint_host(lb_dns, 443)
Issue-Commit: 7880c70584ef7e8544f1acdfb6a18c356195cbc0

# acm__elbv2: the ALB's HTTPS endpoint host is published as an unserved "<name>-<id>.<region>.elb.localhost:<port>" authority, so the imported/rotated certificate is never presented

> _Note: this issue was identified against the code base at commit `7880c70584ef7e8544f1acdfb6a18c356195cbc0`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateLoadBalancer

## Description
Cause 1 of 1: the load balancer's published endpoint host is not a host the emulator serves, so no TLS handshake against the load balancer ever happens.
AWS: Smithy (ELBv2 LoadBalancer.DNSName, String) — "The public DNS name of the load balancer". DNSName is a bare host name with no port, of the shape `<lb-name>-<id>.<region>.elb.amazonaws.com`, that resolves to the load balancer's node addresses; the HTTPS listener created by CreateListener terminates TLS on that host and presents the ACM certificate bound to the listener (and, after ModifyListener/AddListenerCertificates, the rotated leaf).
Emulator: DNSName is published as `<lb-name>-<id>.<region>.elb.localhost:<port>` — an authority (host plus port) whose host the emulator does not serve; the emulator answers only on a loopback address. The check is refused before any TLS is attempted: `simparity.published.PublishedUrlRejected: endpoint_host was given <name>-<id>.us-west-2.elb.localhost:<port> (published by the emulator or built by the check): its host is not one of the emulator's own hosts; a customer of the emulator needs an own host[:port]: the endpoint host, a documented own host or, for a loopback endpoint, a loopback address`.
Why: a client that imports a certificate into ACM, binds it to an HTTPS listener and then connects to the load balancer's DNS name can neither complete a handshake nor observe which leaf certificate is presented; certificate rotation on a live listener is unverifiable.
Fix: the DNSName synthesis in the ELBv2 CreateLoadBalancer handler and the load-balancer data-plane (HTTPS) listener publishing — the announced host must be one the emulator is reached on, and DNSName must carry no port.
Traces: acm__elbv2.acm-alb-https-listener-serves-the-imported-certificate, acm__elbv2.live-listener-certificate-rotation-swaps-the-presented-leaf-with-no-dropped-request. Same root cause as the already-filed per-suite issues 20261206T173848Z-cloudwatch-ec2-elbv2-createloadbalancer-publishes-dnsname-as-an.md and 20261206T151758Z-cognito-idp-elbv2-createloadbalancer-publishes-dnsname-as-an.md, neither of which carries these two replay keys.

## Evidence
Expected: DescribeLoadBalancers returns DNSName as a port-less host name the emulator serves, and a TLS connection to `<DNSName>:443` presents the ACM certificate bound to the listener. Actual: `simparity.published.PublishedUrlRejected: endpoint_host was given sim2real-xsvc-lb-1e36e1fdcc27-1156808127.us-west-2.elb.localhost:45171 (published by the emulator or built by the check): its host is not one of the emulator's own hosts; a customer of the emulator needs an own host[:port]: the endpoint host, a documented own host or, for a loopback endpoint, a loopback address` (the generated name and port differ per run; the defect is that the published host is not served and the value is an authority, not a host name).

## Steps to Reproduce
1. ImportCertificate into ACM.
2. CreateLoadBalancer (internet-facing ALB, two subnets), CreateTargetGroup, CreateListener on 443 with the imported certificate.
3. DescribeLoadBalancers and read DNSName: it is `<name>-<id>.<region>.elb.localhost:<port>`.
4. Open a TLS connection to that host and read the presented leaf: the host is not served by the emulator, so the connection cannot be made (the harness refuses the published endpoint host).
