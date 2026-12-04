Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: acm__cloudfront__iam__lambda__route53__s3.cloudfront-alternate-domain-serves-its-acm-certificate-and-signed-content
Issue-Key: acm__cloudfront__iam__lambda__route53__s3.cloudfront-alternate-domain-serves-its-acm-certificate-and-signed-content|_poll_https#39|TimeoutError|raise TimeoutError(f"{description}: the run budget ended first; not graded")
Issue-Commit: 6f7be74554f3a5a00f9f6795a4444f357525f788

# acm__cloudfront__iam__lambda__route53__s3: a Deployed distribution's alternate domain name never answers at the edge, so the ACM viewer certificate and signed-URL enforcement are unreachable

> _Note: this issue was identified against the code base at commit `6f7be74554f3a5a00f9f6795a4444f357525f788`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateDistribution

## Description
Cause 1 of 1: a distribution that CloudFront reports as Deployed, carrying an alternate domain name (CNAME) and an ACM viewer certificate, serves nothing at its edge over HTTPS — so neither the TrustedKeyGroups refusal nor the certificate presented for that name can be observed.

Failing check ids for this cause: acm__cloudfront__iam__lambda__route53__s3.cloudfront-alternate-domain-serves-its-acm-certificate-and-signed-content

NOTE: this is net-new against the already-open issue 20261117T134237Z-acm-cloudfront-iam-lambda-route53-s3-a-route-53-public-hosted-zone-s-delegated.md, which owns the SAME check at an EARLIER frame (_poll_until, "every name server of the zone answering over TCP"). That DNS step is now reached and passed by the check — every delegated name server answered the A and AAAA alias authoritatively — and the replay now stops one step later, inside _poll_https on the HTTPS edge. The open DNS issue therefore does not cover this cause, and the suite did not mark the check as owned.

AWS: Smithy (cloudfront, 2020-05-31) CreateDistribution POST /2020-05-31/distribution -> 201 with output member `Distribution` (and header `Location`/`ETag`); DistributionConfig carries `Aliases` (the alternate domain names), `ViewerCertificate.ACMCertificateArn` + `SSLSupportMethod=sni-only` + `MinimumProtocolVersion`, and `DefaultCacheBehavior.TrustedKeyGroups`. GetDistribution reports `Distribution.Status`; AWS only reports `Deployed` once the configuration is live at the edge. The edge's own HTTP/TLS behavior is not in the Smithy model, so for that part: recorded behavior only. Recorded behavior: once the distribution is Deployed and an alias record points at its published DomainName, an HTTPS request to `https://<alternate-domain-name>/<key>` sent to the published distribution host, with SNI and Host set to the alternate domain name, (a) completes a TLS handshake presenting the ACM certificate issued for that name — subjectAltName DNS entries exactly [<alternate-domain-name>] and subject commonName exactly <alternate-domain-name>; (b) when the cache behavior has TrustedKeyGroups enabled and the request carries no signature, is answered HTTP 403 with CloudFront's XML error document whose fixed text includes the element `<Code>MissingKey</Code>` and never the origin object's bytes; (c) when the same request carries a valid canned-policy signature (Expires, Signature, Key-Pair-Id derived from the request's own key pair and the distribution's public key id), is answered HTTP 200 with the origin object's bytes fetched through the OAC-signed S3 origin. The 403/MissingKey body is the fixed error-document text; the only request-derived values in it are the request id and the requested host/path.

Emulator: every poll of the alternate domain name over HTTPS fails to reach an accepting answer. `_poll_https` retries transport, TLS and HTTP errors for its whole bounded window and never sees `403` with `<Code>MissingKey</Code>`; the poll consumes the remaining run budget and raises, verbatim: `TimeoutError: the alternate domain name answering an unsigned request: the run budget ended first; not graded`, from check line 595 via `_poll_https` (check line 273). Everything before that point succeeded against the emulator: the ACM certificate for the name reached ISSUED via its DNS validation record, the bucket/public key/key group/OAC were created, CreateDistribution returned the distribution, GetDistribution reported `Deployed`, GetDistribution's config echoed `Aliases.Items == [<name>]` and `ViewerCertificate.ACMCertificateArn`/`CertificateSource == "acm"`, and the Route 53 A and AAAA aliases to the published DomainName went INSYNC and were answered authoritatively by every delegated name server. So the control plane accepted and published the distribution; nothing is listening for viewer requests on the address it published. This is the same shape as the many open edge-data-plane issues (e.g. 20261125T052443Z-cloudfront-s3-the-distribution-s-published-domainname-resolves.md), none of which carries this check's replay key or its alternate-domain/ACM-certificate and signed-URL assertions.

Why: a client that provisions a CloudFront distribution with its own domain name gets a distribution the emulator calls `Deployed` and a DNS name that resolves, but no viewer request ever completes. Private-content enforcement is unobservable: an unsigned request is neither refused with 403 MissingKey nor served, and a correctly signed URL is never served 200, so a caller cannot tell a working signer from a broken one. The ACM certificate the distribution claims to present is never presented, so hostname/SAN verification against the alternate domain name — the whole point of an alternate domain name — cannot be exercised, and the CloudFront/ACM/Route 53/S3-OAC composition silently reaches no verdict instead of failing fast.

Fix: the CloudFront edge (viewer-facing) data plane — the TLS/HTTP listener that must be reachable on the host a distribution publishes in `Distribution.DomainName`, its SNI/Host-based selection of the distribution by alternate domain name, its presentation of the ACM certificate named by `ViewerCertificate.ACMCertificateArn`, its TrustedKeyGroups signature check and MissingKey error document, and its OAC-signed fetch from the S3 origin. The control-plane status path that reports `Deployed` belongs with it: it must not report `Deployed` for a configuration the edge cannot serve.

Traces: acm__cloudfront__iam__lambda__route53__s3.cloudfront-alternate-domain-serves-its-acm-certificate-and-signed-content (verdict: error).

## Evidence
Expected (recorded AWS behavior), after CreateDistribution + GetDistribution reports Status=Deployed and the Route 53 alias is INSYNC:
  GET https://<alternate-domain-name>/object.txt  (sent to the published Distribution.DomainName, SNI and Host = <alternate-domain-name>)
    -> TLS handshake presents the ACM certificate for that name: subjectAltName DNS == [<alternate-domain-name>], subject commonName == <alternate-domain-name>
    -> HTTP 403, body is CloudFront's error document containing the fixed element <Code>MissingKey</Code>, and NOT the origin bytes
  GET https://<alternate-domain-name>/  -> HTTP 403 with <Code>MissingKey</Code>
  GET https://<alternate-domain-name>/object.txt?Expires=...&Signature=...&Key-Pair-Id=<public key id>  -> HTTP 200 with the stored object bytes
  acm DescribeCertificate(<cert arn>).Certificate.InUseBy == [<distribution ARN>]

Actual (emulator): no HTTPS answer is ever obtained on the alternate domain name. The bounded poll retries transport/TLS/HTTP errors for its whole window and raises, verbatim:

  File "check_acm__cloudfront__iam__lambda__route53__s3_cloudfront_alternate_domain_serves_its_acm_certificate_and_signed_content.py", line 595, in run
      status, body, peer = _poll_https(
  File "check_acm__cloudfront__iam__lambda__route53__s3_cloudfront_alternate_domain_serves_its_acm_certificate_and_signed_content.py", line 273, in _poll_https
      raise TimeoutError(f"{description}: the run budget ended first; not graded")
  TimeoutError: the alternate domain name answering an unsigned request: the run budget ended first; not graded

Everything the check asserted before that point passed against the emulator, which localises the gap to the edge and not to setup:
  - acm RequestCertificate -> DNS validation record published -> after UPSERT, DescribeCertificate Status == ISSUED
  - s3 CreateBucket / PutPublicAccessBlock / PutObject, cloudfront CreatePublicKey / CreateKeyGroup / CreateOriginAccessControl, CreateDistribution, TagResource, s3 PutBucketPolicy — all accepted
  - route53 ChangeResourceRecordSets CREATE of the A and AAAA aliases -> GetChange Status == INSYNC
  - cloudfront GetDistribution -> Distribution.Status == "Deployed"; DistributionConfig.Aliases.Items == [<name>]; ViewerCertificate.ACMCertificateArn == <cert arn> and CertificateSource == "acm"
  - every name server in the zone's DelegationSet answered type A and AAAA for <name> authoritatively (rcode 0, aa set), as address records and not a CNAME

The steps after the failing poll were therefore never reached and are also unverified: the default-path 403/MissingKey, the signed-URL 200 returning the stored bytes through the OAC, and DescribeCertificate InUseBy naming exactly the distribution ARN.

## Steps to Reproduce
1. Find (or create) a public Route 53 hosted zone; take its apex and DelegationSet.NameServers.
2. acm (us-east-1) RequestCertificate for <label>.<apex> with ValidationMethod=DNS; publish the DomainValidationOptions ResourceRecord into the zone; wait for Status == ISSUED.
3. s3 CreateBucket, PutPublicAccessBlock (all four flags true), PutObject key "object.txt" with known bytes.
4. cloudfront CreatePublicKey with a locally generated RSA public key, CreateKeyGroup over it, CreateOriginAccessControl (OriginAccessControlOriginType=s3, SigningBehavior=always, SigningProtocol=sigv4).
5. cloudfront CreateDistribution with Enabled=true, Aliases.Items=[<label>.<apex>], ViewerCertificate={ACMCertificateArn=<cert arn>, SSLSupportMethod=sni-only, MinimumProtocolVersion=TLSv1.2_2021}, one S3 origin on the bucket with OriginAccessControlId set, and DefaultCacheBehavior with ViewerProtocolPolicy=https-only, the managed CachingDisabled cache policy, and TrustedKeyGroups enabled over the key group. Put a bucket policy allowing cloudfront.amazonaws.com s3:GetObject with AWS:SourceArn = the distribution ARN.
6. route53 ChangeResourceRecordSets CREATE an A and an AAAA alias for <label>.<apex> targeting the distribution's published DomainName (HostedZoneId Z2FDTNDATAQYW2); wait INSYNC.
7. Poll cloudfront GetDistribution until Status == Deployed.
8. Open a TLS connection to the published distribution host on port 443 with SNI = <label>.<apex>, and send `GET /object.txt HTTP/1.1` with `Host: <label>.<apex>`.
9. Observe: no answer is ever obtained — the poll retries transport/TLS/HTTP failures until its budget ends and raises `TimeoutError: the alternate domain name answering an unsigned request: the run budget ended first; not graded`. Expected: HTTP 403 whose body contains <Code>MissingKey</Code>, over a certificate whose SAN and CN are exactly <label>.<apex>; then 403/MissingKey on "/"; then HTTP 200 with the stored bytes for a canned-policy signed URL; then acm DescribeCertificate InUseBy == [<distribution ARN>].
