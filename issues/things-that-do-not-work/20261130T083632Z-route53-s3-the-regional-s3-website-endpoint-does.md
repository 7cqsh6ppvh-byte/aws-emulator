Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: route53__s3.route53-record-selects-the-s3-website-bucket-by-host-header
Issue-Key: route53__s3.route53-record-selects-the-s3-website-bucket-by-host-header|run#17|AssertionError|assert status == 200, (
Issue-Commit: 4dd5310f11bee6c86169f6a7337775efa853e0f9

# route53__s3: the regional S3 website endpoint does not select a bucket from a bare Host header — a website GET is refused 404 UnknownService by the front-door service router

> _Note: this issue was identified against the code base at commit `4dd5310f11bee6c86169f6a7337775efa853e0f9`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetObject

## Description
REOPENS 20261117T213222Z-s3-4-net-new-causes-no-static-website.md: its fix left the call refused. The regional website endpoint hostname now resolves (that is new since open issue 20261129T052816Z-route53-s3-neither-spelling-of-the-regional-s3.md, which carries this same check at the EARLIER `_website_host` resolution stage and therefore does not cover this one — this replay reached the HTTP exchange), but the address it resolves to does not serve the S3 static-website data plane for a request whose Host is the bucket name. Open issue 20261126T115748Z-s3-the-static-website-data-plane-is-unreachable.md covers the `s3`-service checks that cannot address a website endpoint at all; it is about the `<bucket>.s3-website-<region>` virtual-host shape and names no replay key of this check.

Cause 1 of 1: a request arriving at the REGIONAL S3 website endpoint address with the bucket's name as its bare Host header is not routed to the website surface at all — the emulator's front door tries to read a SERVICE name out of the Host's first label and refuses the request.

AWS: recorded behavior only — the Smithy model describes the configuration operations (com.amazonaws.s3#PutBucketWebsite, #GetBucketWebsite) but not the serving endpoint. S3's documented website behavior is that the REGIONAL website endpoint (`s3-website-<region>.amazonaws.com` or `s3-website.<region>.amazonaws.com`) selects the bucket by the request's HTTP Host header: the bucket whose NAME equals the Host is served. This is what makes a CNAME from a customer domain to the regional website endpoint work, and it requires the bucket name to be the DNS name (here `www.<zone>`), a name that contains no `s3-website` label. A GET `/` on a bucket with `IndexDocument{Suffix:index.html}` whose policy grants the request `s3:GetObject` answers HTTP 200 with the index object's bytes and the object's `Content-Type` (`text/html; charset=utf-8` as uploaded). The SAME address addressed with a Host for which no bucket exists answers HTTP 404 with S3's HTML error page whose fields carry Code `NoSuchBucket` and the sentence AWS words for that class ("The specified bucket does not exist."); the fixed text is that status/code/sentence, the variable parts are the bucket (Host) name and the per-request ids.

Emulator: the request is answered by the generic front-door router, not by S3 at all: HTTP 404, `content-type: application/x-amz-json-1.1`, `x-amzn-errortype: UnknownService`, body `{"__type":"UnknownService","message":"no emulated service is registered for 'www'"}` — i.e. the leading label of the Host (`www`) was interpreted as a service token. `services/service-com-amazonaws-s3-amazons3/src/service/website_endpoint.rs` documents that it recognises a website request only when "the host's first label is the bucket and the label after it begins with WEBSITE_ENDPOINT_LABEL", so a bare-bucket Host (the regional-endpoint form) never reaches `addressed_website` and falls through to the service lookup. Consequently neither the 200 + index document nor the control answer (404 with `NoSuchBucket` for a Host with no bucket) can be produced.

Why: the whole "Route 53 record in front of an S3 website bucket" pattern is unusable. A client that creates a bucket named after its domain, enables website hosting and CNAMEs the name at the regional website endpoint gets a JSON `UnknownService` 404 from an AWS-shaped front door instead of its site, and a 404 whose body names no S3 error code at all, so error handling keyed on `NoSuchBucket`/`NoSuchKey` sees nothing it can parse. It also means every request whose Host's first label is not a registered service token is refused rather than dispatched, so Host-header-addressed data planes in general are unreachable at that address.

Fix: the front-door host-based request router must recognise a request arriving on the published regional S3 website endpoint address and hand it to the S3 website surface with the whole Host taken as the bucket name, instead of parsing the first Host label as a service token; and `website_endpoint.rs`'s address recognition must accept the regional-endpoint form (bare bucket-name Host, no `s3-website` label in the Host) in addition to the `<bucket>.s3-website[-.]<region>` virtual-host form, then apply its existing index-document/anonymous-read rules and answer 404 `NoSuchBucket` for a Host with no such bucket.

Traces: route53__s3.route53-record-selects-the-s3-website-bucket-by-host-header (assertion at check line 835); emulator component: services/service-com-amazonaws-s3-amazons3/src/service/website_endpoint.rs (module doc, lines 16-21, on how a website request is identified) and the workspace front-door service router that emits `UnknownService`/"no emulated service is registered for".

## Evidence
Replay detail, verbatim:
  File "check_route53__s3_route53_record_selects_the_s3_website_bucket_by_host_header.py", line 835, in run
    assert status == 200, (
  AssertionError: the S3 website endpoint at 127.0.0.1 must serve the bucket named www.sim2real-behav-s3site<id>.example.test with 200 when addressed with it as Host, got 404 / {'content-type': 'application/x-amz-json-1.1', 'x-amzn-errortype': 'UnknownService', 'content-length': '83', 'connection': 'close', 'date': '<date>'} / '{"__type":"UnknownService","message":"no emulated service is registered for \'www\'"}'

Expected (AWS): HTTP 200, `content-type: text/html; charset=utf-8`, body = the uploaded index.html bytes; and for the control request to the same address with a Host from the same zone that names no bucket, HTTP 404 whose body carries Code `NoSuchBucket` and AWS's sentence for that class.
Actual (emulator): HTTP 404, `x-amzn-errortype: UnknownService`, JSON body `{"__type":"UnknownService","message":"no emulated service is registered for '<first Host label>'"}` — no S3 error code, no HTML error page, so the control request cannot be distinguished from the hit either.

Everything before this point succeeded in this replay: the bucket, its public-access block, its Referer-conditioned bucket policy, PutBucketWebsite, the index object, the hosted zone, the CNAME to the regional website endpoint, and the authoritative DNS answer for the record (rcode 0, aa=true, TTL 60 served verbatim) — and the regional website endpoint hostname resolved, which is the stage the older open route53__s3 issue is keyed on. The bucket/zone name, the loopback address, the port and the date above are per-run values; the requirement is that the Host header selects the bucket at the regional website endpoint, and the status/code/content-type of the two answers.

## Steps to Reproduce
1. Create a public hosted zone for a `.test` domain, e.g. `sim2real-behav-s3site<id>.example.test.`
2. CreateBucket named exactly `www.<zone name without trailing dot>`; PutPublicAccessBlock with BlockPublicPolicy/RestrictPublicBuckets false; PutBucketPolicy allowing `s3:GetObject` on `arn:aws:s3:::<bucket>/*` under a `aws:Referer` StringEquals condition; PutBucketWebsite with `{"IndexDocument":{"Suffix":"index.html"}}`; PutObject `index.html` with ContentType `text/html; charset=utf-8`.
3. Resolve the regional S3 website endpoint (`s3-website-<region>.amazonaws.com` or `s3-website.<region>.amazonaws.com`) and UPSERT a CNAME `www.<zone>` -> that hostname; wait for INSYNC and confirm the zone's nameserver answers it authoritatively.
4. From inside the emulated environment, send a raw `GET / HTTP/1.1` to the resolved website-endpoint address on port 80 with `Host: <bucket>` and the matching `Referer`. Expected: HTTP 200, `content-type: text/html...`, the index document's bytes. Observed: HTTP 404 with `x-amzn-errortype: UnknownService` and body `{"__type":"UnknownService","message":"no emulated service is registered for 'www'"}`.
5. Repeat step 4 against the SAME address with `Host: absent.<zone>` (a name with no bucket). Expected: HTTP 404 whose body names Code `NoSuchBucket`. Observed: the same `UnknownService` envelope, so Host-header bucket selection is not happening at all.
6. Confirm the Route 53 side is intact: ListResourceRecordSets still shows the CNAME to the website endpoint.
