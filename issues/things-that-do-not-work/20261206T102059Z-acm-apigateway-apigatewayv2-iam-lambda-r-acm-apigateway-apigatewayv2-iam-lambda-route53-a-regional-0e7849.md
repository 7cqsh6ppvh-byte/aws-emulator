Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: acm__apigateway__apigatewayv2__iam__lambda__route53.rest-and-http-api-custom-domains-route-mapped-paths-to-iam-authorized-routes
Issue-Key: acm__apigateway__apigatewayv2__iam__lambda__route53.rest-and-http-api-custom-domains-route-mapped-paths-to-iam-authorized-routes|_zone_servers#44|AssertionError|assert soa and soa[0] != zone, (
Issue-Commit: 71cbddc642c47ffcad5d0ad1b2205fab1d4aadd3

# acm__apigateway__apigatewayv2__iam__lambda__route53: a REGIONAL custom domain's regionalDomainName is still an <ip>:<port> authority — the host's parent "zone" now answers NXDOMAIN, so nothing can be pointed at the regional endpoint

> _Note: this issue was identified against the code base at commit `71cbddc642c47ffcad5d0ad1b2205fab1d4aadd3`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateDomainName

## Description
1 net-new root cause for this service group, grounded in the one failing check the replay report marks neither ALREADY FILED nor OWNED (its replay key moved: the failure is no longer the TimeoutError inside the bounded poll but an AssertionError inside _zone_servers, so no open issue carries it).

Related open issue, which does NOT carry this check's current replay key: issues/things-that-do-not-work/20261127T110935Z-acm-apigateway-apigatewayv2-iam-lambda-r-acm-apigateway-apigatewayv2-iam-lambda-route53-a-regional.md names the same cause (regionalDomainName is an IP:port literal) at the earlier failure site. The cause reproduces unchanged at a new site and is re-filed here with that evidence; a fixer closing one should close both. This is a published-value divergence, not a refusal, so it is not a reopened refusal.

Cause 1 of 1: the host published for a REGIONAL custom domain's regional endpoint is an address-and-port authority rather than a DNS host name in a zone the emulator answers for.
Failing check ids: acm__apigateway__apigatewayv2__iam__lambda__route53.rest-and-http-api-custom-domains-route-mapped-paths-to-iam-authorized-routes

AWS: Smithy (com.amazonaws.apigateway, backplanecontrolservice model) — CreateDomainName -> POST /domainnames; DomainName$regionalDomainName is documented "The domain name associated with the regional endpoint for this custom domain name. You set up this association by adding a DNS record that points the custom domain name to this regional domain name. The regional domain name is returned by API Gateway when you create a regional endpoint", and DomainName$regionalHostedZoneId "The region-specific Amazon Web Services Route 53 Hosted Zone ID of the regional endpoint". The member is therefore a DNS HOST NAME: it carries no port and is no address literal, it is the target of the CNAME or Route 53 ALIAS the caller is instructed to create, and the zone that holds it is delegated and answers for it (on AWS the value has the shape d-<id>.execute-api.<region>.amazonaws.com, whose parent zone answers NS and A queries). The concrete host and region labels are per-environment values; what is required is the FORM — a resolvable host name, no port — and that the name resolve where the emulator is reached.

Emulator: GetDomainName (and the CreateDomainName that minted the record) publishes regionalDomainName as the `host:port` authority of the socket the create opened. In this replay the value was '127.0.0.1:46197'. A client that takes the parent of that "name" (everything after the first label, here '0.0.1:46197') and asks for its name servers is answered rcode 3 (NXDOMAIN), non-authoritative, with no NS and no SOA records — the relay's own recursive resolver answered {'resolver': (3, False, [], [])} — so the check fails with: AssertionError: no name servers found for the zone holding '127.0.0.1:46197': '0.0.1:46197' answered {'resolver': (3, False, [], [])}. The control plane up to that point all succeeds: the ACM certificate reaches ISSUED, the REST domain reaches domainNameStatus AVAILABLE, the HTTP API custom domain reaches DomainNameStatus AVAILABLE and its v2 ApiMapping is listed. The source of the value is explicit: services/service-com-amazonaws-apigateway-backplanecontrolservice/src/ops/create_domain_name.rs stores regional_domain_name as `endpoint.authority().to_string()` from crate::state::open_custom_domain_endpoint, falling back to regional_endpoint_domain_name(&endpoint_id, &region) — the correct host-name form — only when the engine vends no listener.

Why: regionalDomainName is the ONE value AWS hands a caller to wire a custom domain up. A CNAME's RDATA and a Route 53 ALIAS AliasTarget.DNSName may not be an IP address and may not carry a port, so a client doing exactly what the documentation says cannot create the record at all, and a client that waits for the regional host to resolve before using the domain is answered NXDOMAIN forever. Everything behind the name — the REST base path mapping, the HTTP API ApiMapping key, the AWS_IAM route behind them, the certificate served for the custom name — becomes unreachable, and the failure surfaces as a DNS error with no AWS API call to diagnose.

Fix: the apigateway CreateDomainName / GetDomainName handlers' publication of the regional endpoint host (and the same publication of apigatewayv2 DomainNameConfigurations[].ApiGatewayDomainName, which this check reads next and never reached), together with the emulator's DNS plane: publish a DNS host name whose parent zone the emulator answers authoritatively for, resolving to the address the custom-domain socket is reached on, and carry the listening port out of band instead of inside a member the model declares to be a domain name.

Traces: acm__apigateway__apigatewayv2__iam__lambda__route53.rest-and-http-api-custom-domains-route-mapped-paths-to-iam-authorized-routes (mismatch). Component files: services/service-com-amazonaws-apigateway-backplanecontrolservice/src/ops/create_domain_name.rs (regional_domain_name = endpoint.authority(); the regional_endpoint_domain_name fallback); src/state.rs (open_custom_domain_endpoint, DomainNameEntry::regional_domain_name / regional_hosted_zone_id).

## Evidence
Expected (AWS): after apigateway CreateDomainName(domainName=<rest name>, endpointConfiguration={types:['REGIONAL']}, regionalCertificateArn=<ISSUED cert>) reaches domainNameStatus=AVAILABLE, GetDomainName()['regionalDomainName'] is a DNS host name with NO port and no address literal, whose parent zone answers an NS query authoritatively (NOERROR, AA set, NS records present) and which itself resolves to the address the regional endpoint is reached on; the same holds for apigatewayv2 GetDomainName()['DomainNameConfigurations'][0]['ApiGatewayDomainName'].

Actual (emulator): regionalDomainName is the socket's `host:port` authority — recorded '127.0.0.1:46197'. Taking the parent of that value ('0.0.1:46197') and querying NS through the vantage function's own recursive resolver returns rcode 3 (NXDOMAIN), AA=false, zero answer and zero authority records: {'resolver': (3, False, [], [])}. Verdict mismatch; the assertion raised verbatim:
  File "check_acm__apigateway__apigatewayv2__iam__lambda__route53_rest_and_http_api_custom_domains_route_mapped_paths_to_iam_authorized_routes.py", line 388, in _zone_servers
    assert soa and soa[0] != zone, (
  AssertionError: no name servers found for the zone holding '127.0.0.1:46197': '0.0.1:46197' answered {'resolver': (3, False, [], [])}
The address 127.0.0.1 and the port 46197 are per-run environment values and are not the requirement; the divergence is that a member the model declares to be a domain name carries an address and a port and lies in no zone the emulator answers for. Everything before this point succeeded (certificate ISSUED, REST domain AVAILABLE, HTTP API domain AVAILABLE with its v2 mapping listed), and everything after it — the signed GET through the base path mapping, the 403 envelopes for the unsigned GETs, the served certificate's SANs — was never exercised.

## Steps to Reproduce
1. Boot the emulator built from this checkout.
2. route53: use the public hosted zone carrying the DNS baseline tag; note its apex and DelegationSet.NameServers.
3. acm: RequestCertificate(ValidationMethod='DNS') for two names under that apex, publish the validation records, and wait until the certificate is ISSUED.
4. apigateway: CreateDomainName(domainName=<rest name>, regionalCertificateArn=<cert>, endpointConfiguration={types:['REGIONAL']}, securityPolicy='TLS_1_2'); poll GetDomainName until domainNameStatus == 'AVAILABLE' and read regionalDomainName. apigatewayv2: CreateDomainName(DomainName=<http name>, DomainNameConfigurations=[{CertificateArn:<cert>, EndpointType:'REGIONAL', SecurityPolicy:'TLS_1_2'}]); poll until DomainNameStatus == 'AVAILABLE' and read DomainNameConfigurations[0].ApiGatewayDomainName.
5. Observe a value of the form <ip>:<port>, e.g. '127.0.0.1:46197'.
6. Take everything after the first label of that value as the parent zone and send it an NS query (through any resolver reachable from the emulated environment). Observe rcode 3 (NXDOMAIN) with no NS and no SOA, so no name server for the published host can be found and no DNS query for the host can even be formed. On AWS the published value is a resolvable execute-api host name with no port, whose parent zone answers NS authoritatively.
7. Replay acm__apigateway__apigatewayv2__iam__lambda__route53.rest-and-http-api-custom-domains-route-mapped-paths-to-iam-authorized-routes to confirm; once the published host is a name the emulator's DNS answers, the check proceeds to the mapped-path signed/unsigned legs it has never reached.
