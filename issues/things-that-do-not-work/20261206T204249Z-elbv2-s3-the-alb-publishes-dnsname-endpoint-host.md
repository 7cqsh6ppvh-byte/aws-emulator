Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: elbv2__s3.alb-access-log-lines-are-delivered-to-s3-with-the-documented-fields elbv2__s3.log-edge-producers-alb-access-log-502-record-differs-from-target-status elbv2__s3.log-edge-producers-alb-https-access-log-records-negotiated-tls-and-sni
Issue-Key: elbv2__s3.alb-access-log-lines-are-delivered-to-s3-with-the-documented-fields|_http#45|PublishedUrlRejected|_url, _route = ctx.endpoint_route(url)
Issue-Key: elbv2__s3.log-edge-producers-alb-access-log-502-record-differs-from-target-status|_raw_get#34|PublishedUrlRejected|with socket.create_connection(ctx.endpoint_host(host, 80), timeout=20) as sock:
Issue-Key: elbv2__s3.log-edge-producers-alb-https-access-log-records-negotiated-tls-and-sni|_get#29|PublishedUrlRejected|ip = socket.gethostbyname(ctx.endpoint_host(dns, 443)[0])
Issue-Commit: 7880c70584ef7e8544f1acdfb6a18c356195cbc0

# elbv2__s3: the ALB publishes DNSName/endpoint host as an unserved "<name>-<id>.<region>.elb.localhost:<port>" authority, so no request is ever logged and no access-log record is produced

> _Note: this issue was identified against the code base at commit `7880c70584ef7e8544f1acdfb6a18c356195cbc0`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateLoadBalancer

## Description
Cause 1 of 1: the load balancer's published address is not a host the emulator serves, and it is an authority (host+port) instead of a DNS host name, so no request ever traverses the load balancer and no access-log line is written to S3.
AWS: Smithy (ELBv2 LoadBalancer.DNSName, String) — "The public DNS name of the load balancer": a port-less host name (`<lb-name>-<id>.<region>.elb.amazonaws.com`) resolving to the load balancer's nodes, on which the listener answers. With `access_logs.s3.enabled=true`, each request served at that name produces one access-log record in the configured bucket, carrying the documented fields (including the ELB status code vs. the target status code, and for HTTPS the negotiated TLS version/cipher and the SNI host).
Emulator: DNSName is published as `<lb-name>-<id>.<region>.elb.localhost:<port>`; both the URL and host-only consumers are refused before reaching the emulator: `simparity.published.PublishedUrlRejected: endpoint_url was given http://<name>-<id>.us-west-2.elb.localhost:<port>/ ... its host is not one of the emulator's own hosts; a customer of the emulator needs http(s)://127.0.0.1:<port>/<resource path>, or http(s)://<own host>:<port>/<path> on a per-resource listener` and `PublishedUrlRejected: endpoint_host was given <name>-<id>.us-west-2.elb.localhost:<port> ... its host is not one of the emulator's own hosts`.
Why: a client that enables access logs cannot generate a single logged request through the load balancer, so the documented field layout, the 502-vs-target-status distinction and the HTTPS TLS/SNI fields are all unobservable.
Fix: the DNSName synthesis in the ELBv2 CreateLoadBalancer handler and the ELBv2 data-plane (HTTP and HTTPS) listener publishing; the access-log writer depends on requests actually being served at the announced address.
Traces: elbv2__s3.alb-access-log-lines-are-delivered-to-s3-with-the-documented-fields, elbv2__s3.log-edge-producers-alb-access-log-502-record-differs-from-target-status, elbv2__s3.log-edge-producers-alb-https-access-log-records-negotiated-tls-and-sni. Open issues 20261110T210333Z-elbv2-s3-an-alb-s-https-listener-refuses.md, 20261111T030957Z-elbv2-s3-the-alb-answers-http-502-for.md and 20261116T152201Z-elbv2-s3-the-alb-access-log-entry-s.md cover neighbouring symptoms and do not carry these replay keys.

## Evidence
Expected: a request served at `http(s)://<DNSName>:<listener port>/` yields one access-log record in the S3 bucket with the documented space-separated fields. Actual: the request is refused at the published address — `simparity.published.PublishedUrlRejected: endpoint_url was given http://<name>-<id>.us-west-2.elb.localhost:<port>/ ... its host is not one of the emulator's own hosts; a customer of the emulator needs http(s)://127.0.0.1:<port>/<resource path>` (HTTP checks) and `PublishedUrlRejected: endpoint_host was given <name>-<id>.us-west-2.elb.localhost:<port> ... its host is not one of the emulator's own hosts` (HTTPS/host checks). Generated names and ports are per-run values.

## Steps to Reproduce
1. Create an S3 bucket with the ELB log-delivery grant; CreateLoadBalancer and ModifyLoadBalancerAttributes with access_logs.s3.enabled=true and the bucket/prefix.
2. CreateTargetGroup + RegisterTargets + CreateListener (HTTP 80 and HTTPS 443).
3. Read DNSName and issue a request to it; then list the bucket for log objects. The published `...elb.localhost:<port>` host is not served by the emulator, so no request is served and no log object appears.
