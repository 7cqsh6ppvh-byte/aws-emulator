Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: acm__cloudfront__iam__lambda__route53__s3.cloudfront-alternate-domain-serves-its-acm-certificate-and-signed-content
Issue-Key: acm__cloudfront__iam__lambda__route53__s3.cloudfront-alternate-domain-serves-its-acm-certificate-and-signed-content|run#38|AssertionError|assert records and all(r[0] == name.lower() and r[1] == qtype for r in records), (
Issue-Commit: 9fba1bedce7529594295df90c82bc2934b843171

# acm__cloudfront__iam__lambda__route53__s3: an A/AAAA alias record targeting a CloudFront distribution is answered with no records at all by the zone's name servers

> _Note: this issue was identified against the code base at commit `9fba1bedce7529594295df90c82bc2934b843171`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ChangeResourceRecordSets

## Description
Cause 1 of 1: a Route 53 alias record whose AliasTarget is a CloudFront distribution is never answered by the zone's delegated name servers.
AWS: an alias record is answered by Route 53 as records of the QUERIED type (A, type 1, and AAAA, type 28) published UNDER THE ALIASED NAME — never as a CNAME and never as an empty answer. Smithy ResourceRecordSet.AliasTarget is "Alias resource record sets only: Information about the Amazon Web Services resource, such as a CloudFront distribution or an Amazon S3 bucket, that you want to route traffic" to, and ResourceRecordSet.TTL states that for an alias record "Amazon Route 53 uses the value of TTL for the alias target". A query to any name server in DelegationSet.NameServers for the alternate domain name therefore returns one or more records whose owner name is the aliased name and whose type is the queried type, authoritatively.
Emulator: the name server answers the alias name with an EMPTY record list for the queried type — the check's assertion that every returned record is owned by the aliased name and has the queried type fails with 'answered []'. The alias target (the CloudFront distribution's domain) is stored but never expanded into addresses under the aliased name.
Why: a client that fronts a CloudFront distribution with a custom alternate domain name cannot resolve that name at all, so the whole HTTPS data plane behind it — the ACM certificate presented for the alternate domain, signed-URL/signed-cookie content delivery — is unreachable. The CloudFront + ACM + Route 53 pattern (the standard way to serve a custom domain) is unusable, and the failure looks like a DNS outage rather than a configuration error.
Fix: the alias path of the route53 authoritative answer synthesis must resolve an AliasTarget that names a CloudFront distribution to the distribution's address records and serve them, as A/AAAA under the aliased name, with the alias target's TTL. This is the same alias-expansion gap the route53-only bundle filed in this sweep reports for alias/TTL answers; the already-open 20261117T134237Z-acm-cloudfront-iam-lambda-route53-s3-a-route-53-public-hosted-zone-s-delegated.md describes the EARLIER state in which the delegated name servers answered no DNS query at all and does not cover an empty alias answer, and 20261121T065912Z-acm-ec2-elbv2-iam-lambda-route53 covers the ALB alias, not the CloudFront one.
Traces: acm__cloudfront__iam__lambda__route53__s3.cloudfront-alternate-domain-serves-its-acm-certificate-and-signed-content

## Evidence
Replay output, verbatim:
  File "check_acm__cloudfront__iam__lambda__route53__s3_cloudfront_alternate_domain_serves_its_acm_certificate_and_signed_content.py", line 588, in run
    assert records and all(r[0] == name.lower() and r[1] == qtype for r in records), (
  AssertionError: an alias to a distribution is answered as type 28 records under the aliased name, never a CNAME; <one of the zone's awsdns name servers> answered []

Expected (AWS): a non-empty answer section whose records are owned by the aliased name and are of the queried type (1 for A, 28 for AAAA), served authoritatively by any name server listed in the zone's DelegationSet.NameServers.
Actual (emulator): an empty answer list for the alias name.
The control-plane calls in the check (the ACM certificate, the CloudFront distribution, the S3 origin, the IAM role and the Route 53 alias record set) all succeed, and the DNS wire is reachable in this run, so the divergence is confined to alias expansion in the answer path. The specific name-server hostname in the message is a per-run value.

## Steps to Reproduce
1. Create a public hosted zone and read DelegationSet.NameServers.
2. Request an ACM certificate for an alternate domain name inside that zone and complete DNS validation.
3. Create a CloudFront distribution with that alternate domain name as an alias and the ACM certificate as its viewer certificate.
4. ChangeResourceRecordSets UPSERT an A record set and an AAAA record set at the alternate domain name, each with an AliasTarget naming the distribution's domain name and the CloudFront hosted zone id, omitting TTL and ResourceRecords.
5. Send a DNS query over TCP/53 to one of the zone's delegated name servers for the alternate domain name, type A and type AAAA.
6. The reply carries an empty answer section; AWS returns the distribution's address records under the aliased name.
