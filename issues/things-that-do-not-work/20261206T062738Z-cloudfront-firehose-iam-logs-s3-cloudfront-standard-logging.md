Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudfront__firehose__iam__logs__s3.standard-logging-v2-joins-s3-and-firehose-deliveries-on-edge-request-id
Issue-Key: cloudfront__firehose__iam__logs__s3.standard-logging-v2-joins-s3-and-firehose-deliveries-on-edge-request-id|_poll_until#64|Timeout|time.sleep(interval_s)
Issue-Commit: b258bdb0e16b6177ba9a138fe69d16c468c16da4

# cloudfront__firehose__iam__logs__s3: CloudFront standard logging v2 reaches no verdict — one ACCESS_LOGS delivery source fanned out to an S3 and a Firehose destination never produces the joined records, and the check hangs to its cap

> _Note: this issue was identified against the code base at commit `b258bdb0e16b6177ba9a138fe69d16c468c16da4`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateDelivery

## Description
This issue carries 1 net-new root cause in the cloudfront__firehose__iam__logs__s3 behavioral group.

Cause 1 of 1: the CloudFront standard-logging-v2 fan-out scenario never completes. A single CloudWatch Logs delivery source of logType ACCESS_LOGS naming a CloudFront distribution, wired through two deliveries to an S3 bucket destination and to a Firehose (DirectPut) delivery stream destination, yields no access-log record at either destination, and the scenario hangs until the runner's 60 s cap instead of reaching a verdict.

AWS: Smithy (CloudWatch Logs, logs-2014-03-28) models PutDeliverySource(name, resourceArn, logType) -> deliverySource, PutDeliveryDestination(name, outputFormat, deliveryDestinationConfiguration.destinationResourceArn) -> deliveryDestination, and CreateDelivery(deliverySourceName, deliveryDestinationArn, recordFields) -> delivery; each refuses only with ValidationException / ResourceNotFoundException / ConflictException / AccessDeniedException / ServiceQuotaExceededException / ThrottlingException / ServiceUnavailableException, so a well-formed wiring must be accepted and must then deliver. The delivered content itself is not modelled — recorded behavior only: a delivery source created for a distribution ARN reports service "cloudfront" and resourceArns == [that distribution ARN]; an S3 bucket ARN as destinationResourceArn produces deliveryDestinationType "S3" and a Firehose stream ARN produces "FH"; after the distribution reaches Deployed, each viewer request through its DomainName is answered with an X-Amz-Cf-Id and an X-Cache ending in " from cloudfront", and for every such request BOTH destinations receive exactly one JSON record (newline-delimited, gzip-compressed by default) carrying exactly the recordFields configured on the delivery (here x-edge-request-id, cs-uri-stem, sc-status, x-edge-result-type), with x-edge-request-id equal to that request's X-Amz-Cf-Id, sc-status the status the edge returned, and x-edge-result-type the edge outcome (Miss on the first fetch, Hit on a cacheable repeat, Error on a refused origin fetch). The two records for one request id are byte-for-byte identical across the S3 and the Firehose destination. The request ids, bucket names, stream names and object keys in any one run are per-run values, never part of the requirement.

Emulator: the check produces no assertion at all — the replay ends with `Error: Check timed out after 60.0s`. Nothing in the run reports which stage stalls, but every call up to the wiring is a plain control-plane call, and the scenario's only waits are (a) GetDistribution polling for Status=Deployed, (b) repeated GETs through the distribution DomainName waiting for a status plus an X-Amz-Cf-Id and an X-Cache header, and (c) polling the two destination buckets for records keyed by x-edge-request-id. Hypothesis: the OAC-protected S3 origin edge path never answers (the same symptom open issue 20261029T175823Z-cloudfront-s3-an-oac-protected-s3-origin-never.md records as its Cause 1 for a different check and different replay key), and/or the logs delivery pipeline emits no ACCESS_LOGS record for a CloudFront source at all, so stage (c) could never finish even if the edge answered. That open issue does not carry this check's replay key and does not cover the delivery fan-out at all.

Why: a client that configures standard logging v2 — the supported way to get CloudFront access logs into S3 and into Firehose from one source — observes no logs and no error. It cannot tell an unconfigured delivery from a configured one that silently drops records, so any pipeline that consumes CloudFront access logs (analytics, billing, security review) is untestable against the emulator, and a caller that waits for a record waits forever instead of failing fast.

Fix: the CloudWatch Logs vended-log-delivery pipeline (PutDeliverySource / PutDeliveryDestination / CreateDelivery state plus the delivery worker that renders records to an S3 destination and PUTs them to a Firehose destination), and the CloudFront edge data-plane path that must both answer the OAC-signed S3 origin request and emit the per-request access-log record (x-edge-request-id, cs-uri-stem, sc-status, x-edge-result-type) that the delivery consumes.

Traces: cloudfront__firehose__iam__logs__s3.standard-logging-v2-joins-s3-and-firehose-deliveries-on-edge-request-id.

## Evidence
Cause 1, verbatim from the replay report:

### cloudfront__firehose__iam__logs__s3
#### [mismatch] cloudfront__firehose__iam__logs__s3.standard-logging-v2-joins-s3-and-firehose-deliveries-on-edge-request-id
Error: Check timed out after 60.0s

Expected: the scenario runs to completion — three edge requests (200/Miss, 200/Hit, 403/Error), then for each request id both the S3 destination bucket and the Firehose destination bucket hold one JSON record whose key set is exactly {x-edge-request-id, cs-uri-stem, sc-status, x-edge-result-type}, whose cs-uri-stem/sc-status/x-edge-result-type match that request, and whose two copies compare equal (s3_records[rid] == fh_records[rid]).
Actual: no verdict at all; the run is cut off at the 60 s cap with no record delivered to either destination. No assertion from the record-comparison block is ever reached.

The check's own invariants that are therefore unobserved: `src["service"] == "cloudfront" and src["resourceArns"] == [dist_arn]`, `s3_dest["deliveryDestinationType"] == "S3"`, `fh_dest["deliveryDestinationType"] == "FH"`, and `set(rec) == set(RECORD_FIELDS)`.

## Steps to Reproduce
1. Build and boot the emulator from this checkout, then replay cloudfront__firehose__iam__logs__s3.standard-logging-v2-joins-s3-and-firehose-deliveries-on-edge-request-id.
2. Create an origin bucket with one object; create an OAC (OriginAccessControlOriginType=s3, SigningBehavior=always, SigningProtocol=sigv4); CreateDistribution with that bucket as an S3 origin carrying the OAC and DefaultCacheBehavior using the managed CachingOptimized cache policy; put the bucket policy granting cloudfront.amazonaws.com s3:GetObject with the AWS:SourceArn condition.
3. In us-east-1, create an S3 destination bucket (with the AWSLogDeliveryWrite policy for delivery.logs.amazonaws.com) and a second bucket plus an IAM role fronting a Firehose DirectPut stream with an ExtendedS3DestinationConfiguration; wait for the stream to be ACTIVE.
4. logs.PutDeliverySource(name=<src>, resourceArn=<distribution ARN>, logType="ACCESS_LOGS"); logs.PutDeliveryDestination for the S3 bucket ARN and for the Firehose stream ARN (outputFormat=json); logs.CreateDelivery twice from that source, recordFields=[x-edge-request-id, cs-uri-stem, sc-status, x-edge-result-type].
5. Wait for the distribution to report Deployed, then GET /<key> twice (expect 200 Miss then 200 Hit) and GET /<absent-key> once (expect 403 Error) through the distribution DomainName.
6. Poll both destination buckets for JSON records keyed by x-edge-request-id. Observe that no records arrive and the check is cut off at its time cap.
