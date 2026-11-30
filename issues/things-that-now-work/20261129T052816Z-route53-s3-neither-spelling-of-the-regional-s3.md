Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: route53__s3.route53-record-selects-the-s3-website-bucket-by-host-header
Issue-Key: route53__s3.route53-record-selects-the-s3-website-bucket-by-host-header|_website_host#11|AssertionError|assert usable, (
Issue-Commit: 9fba1bedce7529594295df90c82bc2934b843171

# route53__s3: neither spelling of the regional S3 website endpoint resolves, so a Route 53 record cannot be pointed at an S3 website bucket

> _Note: this issue was identified against the code base at commit `9fba1bedce7529594295df90c82bc2934b843171`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutBucketWebsite

## Description
Cause 1 of 1: the emulator exposes no resolvable regional S3 website endpoint, so the standard "Route 53 record in front of an S3 website bucket" pattern cannot be reached.
AWS: a bucket with a website configuration is served from a regional website endpoint whose hostname is one of the two documented spellings for the Region — s3-website-<region>.amazonaws.com (dash form, older Regions) or s3-website.<region>.amazonaws.com (dot form) — and that hostname resolves to an address that serves the bucket selected by the request's Host header. It is the target a Route 53 alias or CNAME record for the bucket's domain points at, and the only way a client reaches website-hosted content.
Emulator: recorded behavior only — both spellings fail name resolution from inside the emulated environment: {'s3-website-<region>.amazonaws.com': {'addresses': [], 'errno': -2, 'error': 'gaierror: [Errno -2] Name or service not known'}, 's3-website.<region>.amazonaws.com': {'addresses': [], 'errno': -2, 'error': 'gaierror: [Errno -2] Name or service not known'}}. The emulator therefore announces no address for the endpoint it must stand in for, and nothing a Route 53 record targets exists.
Why: a client that enables static website hosting and fronts the bucket with a Route 53 record gets a name-resolution failure rather than the bucket's content; it cannot verify host-header-based bucket selection, index/error document behaviour, or the Route 53 record that depends on the website endpoint. This is the same class of defect as the already-fixed delegation-set gap on the route53 side, but for the S3 website endpoint.
Fix: the S3 website data plane must publish a regional website endpoint hostname that resolves to an address the emulator answers on, and serve the bucket selected by the request Host header from it, so the Route 53 record can target it. The endpoint hostname belongs with the S3 service's endpoint/website serving component rather than with any single operation handler.
Traces: route53__s3.route53-record-selects-the-s3-website-bucket-by-host-header

## Evidence
Replay output, verbatim:
  File "check_route53__s3_route53_record_selects_the_s3_website_bucket_by_host_header.py", line 779, in _website_host
    assert usable, (
  AssertionError: neither S3 website endpoint spelling resolved for region <region>: {'s3-website-<region>.amazonaws.com': {'addresses': [], 'errno': -2, 'error': 'gaierror: [Errno -2] Name or service not known'}, 's3-website.<region>.amazonaws.com': {'addresses': [], 'errno': -2, 'error': 'gaierror: [Errno -2] Name or service not known'}}

The resolution is attempted from a vantage point inside the emulated environment (a non-VPC function), not from the runner's own network, and both documented spellings of the regional endpoint are tried. The bucket, its website configuration and the hosted zone are all created successfully beforehand, so the divergence is that the emulator announces no resolvable website endpoint. The Region token in the hostnames is a per-run value.

## Steps to Reproduce
1. CreateBucket and PutBucketWebsite with an index document (and an error document), making the bucket a static website.
2. Create a public hosted zone for the test domain.
3. From inside the emulated environment, resolve the regional S3 website endpoint, trying both spellings: s3-website-<region>.amazonaws.com and s3-website.<region>.amazonaws.com.
4. Both fail with gaierror [Errno -2] Name or service not known, so there is no address for a Route 53 alias/CNAME to target and the bucket's website content cannot be requested with the bucket's Host header.
