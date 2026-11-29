Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudfront__firehose__iam__logs__s3.standard-logging-v2-joins-s3-and-firehose-deliveries-on-edge-request-id
Issue-Key: cloudfront__firehose__iam__logs__s3.standard-logging-v2-joins-s3-and-firehose-deliveries-on-edge-request-id|_poll_until#64|Timeout|time.sleep(interval_s)
Issue-Commit: 631d3efe0a51cfb245a792593992c203bf9758fd

# cloudfront__firehose__iam__logs__s3: the standard-logging-v2 S3+Firehose access-log join still reaches no verdict — the check is killed by the 60 s per-check cap with no frame, status or error code

> _Note: this issue was identified against the code base at commit `631d3efe0a51cfb245a792593992c203bf9758fd`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateDelivery

## Description
One root cause, grounded in one failing behavioral check.

Cause 1 of 1: the CloudFront standard-logging-v2 end-to-end scenario makes no gradable progress — the check is cut off by the per-check harness cap before any graded assertion is reached, so none of the delivery wiring, the edge requests or the delivered access-log records is ever observed. Failing check: cloudfront__firehose__iam__logs__s3.standard-logging-v2-joins-s3-and-firehose-deliveries-on-edge-request-id.

AWS: Smithy (cloudfront 2020-05-31) models Distribution.Status, which reaches 'Deployed' once the distribution is propagated, and Distribution.DomainName as the distribution's CloudFront domain name — an address at which viewer traffic for the distribution is actually served. Smithy (logs 2014-03-28) models PutDeliverySource (name, resourceArn, logType required), PutDeliveryDestination (name required, deliveryDestinationConfiguration, outputFormat) and CreateDelivery (deliverySourceName, deliveryDestinationArn required, recordFields), each answering with the created resource or one of its modeled 400 client errors. The rest is recorded behavior only: on AWS the scenario completes — the firehose DirectPut stream reaches DeliveryStreamStatus=ACTIVE, the distribution reaches Status=Deployed, an ACCESS_LOGS delivery source reads back service='cloudfront' with resourceArns=[the distribution ARN], an S3-bucket-ARN destination reads back deliveryDestinationType='S3' and a Firehose-stream-ARN destination reads back 'FH', three viewer GETs through the distribution's DomainName answer 200/x-edge-result-type Miss, 200/Hit and 403/Error (the OAC bucket policy grants only s3:GetObject, so an absent key is refused 403 rather than disclosed 404) each minting a distinct X-Amz-Cf-Id, and each destination then holds exactly one record per request whose key set is exactly the configured recordFields [x-edge-request-id, cs-uri-stem, sc-status, x-edge-result-type], the S3 copy and the Firehose copy identical for one x-edge-request-id. Bucket/stream names, ids and request ids are per-run values and are not requirements; the requirements are the ACTIVE and Deployed transitions, the S3/FH destination typing, the three edge outcomes, the exact field set and the one-record-per-request join.

Emulator: the replay detail is, in full, `Error: Check timed out after 60.0s` — a harness kill with no stack frame, no assertion message, no HTTP status and no error code. Nothing in the chain settled inside the budget, so nothing was graded; no part of the scenario was observed answering or refusing. Hypothesis (the bare timeout names no call): the body's bounded waits are, in order, firehose CreateDeliveryStream retried past IAM propagation, DescribeDeliveryStream polled to ACTIVE, the logs delivery source/destination/delivery calls, GetDistribution polled to Status=Deployed, the three edge GETs against the published DomainName, then two long polls for the delivered records; the same replay shows sibling cloudfront headings whose distributions serve nothing at their announced edge address, so the Deployed transition and/or the edge leg are the likeliest consumers of the budget.

Why: a client cannot configure or observe CloudFront standard logging v2 at all. The source/destination/delivery lifecycle, the per-request access-log records, their field projection and their joinability across an S3 destination and a Firehose stream are unreachable rather than merely wrong — a caller polling either destination for the record of a request it just made waits indefinitely and is handed no diagnosis to act on.

Fix: whichever component on this path never settles — the CloudFront distribution status machine and the edge data plane that must serve viewer traffic at the distribution's announced DomainName, together with the CloudWatch Logs standard-logging-v2 components (PutDeliverySource / PutDeliveryDestination / CreateDelivery handlers and their state) and the ACCESS_LOGS record producer that must write one projected record per edge request into both the S3 bucket destination and the Firehose delivery stream. Instrumenting which call fails to answer is the first step, since the failure carries no frame at all. Related open issues that do NOT cover this check (the replay reports it owned by none of them, so none carries this run's replay key): 20261126T193853Z-cloudfront-firehose-iam-logs-s3-the-standard-logging-26043d.md and 20261125T050522Z-cloudfront-firehose-iam-logs-s3-the-standard-logging.md name this same check and subject but are keyed on `_poll_until` Timeout frames, and 20261125T165138Z-cloudfront-firehose-iam-logs-s3-createdistribution-publishes-domainname.md is keyed on a fast refusal of the published <id>.cloudfront.net DomainName; this run is a frameless harness kill. This filing re-grounds the cause in this run's evidence and should be closed together with them. Nothing here is refused with a status or an error code, so this is NOT described as a refusal regression.

Traces: cloudfront__firehose__iam__logs__s3.standard-logging-v2-joins-s3-and-firehose-deliveries-on-edge-request-id.

## Evidence
Replay of simparity-behavioral-aws-v1 against the emulator built from this checkout: 662/709 passed (93.4%), 44 mismatched, 3 errored, 0 skipped, bootstrap_signal false. Per-service rate for this heading: cloudfront__firehose__iam__logs__s3 1/2 (50%), 1 failed. get_bootstrap_status reports an empty `pending` list, so no service in this heading is awaiting bootstrap.

Failing check cloudfront__firehose__iam__logs__s3.standard-logging-v2-joins-s3-and-firehose-deliveries-on-edge-request-id, verdict mismatch. Complete detail:
  Error: Check timed out after 60.0s
No frame, no assertion message, no HTTP status, no error code.

Expected (AWS):
- firehose DescribeDeliveryStream reports DeliveryStreamStatus='ACTIVE' for the DirectPut ExtendedS3Destination stream.
- logs PutDeliverySource answers a deliverySource with service='cloudfront' and resourceArns=[the distribution ARN] for logType='ACCESS_LOGS'.
- logs PutDeliveryDestination answers deliveryDestinationType='S3' for an S3 bucket ARN and 'FH' for a Firehose delivery-stream ARN.
- logs CreateDelivery answers one delivery per destination, the pair covering {'S3','FH'}.
- GetDistribution eventually reports Status='Deployed'.
- Three viewer GETs through the distribution's DomainName answer 200 with x-edge-result-type 'Miss', 200 with 'Hit' and 403 with 'Error', each minting a distinct X-Amz-Cf-Id.
- Both destinations then hold one record per request whose key set is exactly {x-edge-request-id, cs-uri-stem, sc-status, x-edge-result-type}, with cs-uri-stem/sc-status/x-edge-result-type matching that request and the S3 record equal to the Firehose record for the same x-edge-request-id.

Actual (emulator): nothing observed. The scenario reached no verdict inside the per-check budget; every assertion above is unreached.

## Steps to Reproduce
1. Create an S3 origin bucket in the run region, put a text object in it, and create a CloudFront origin access control (type s3, SigningBehavior always, SigningProtocol sigv4).
2. CreateDistribution with that bucket as an S3 origin carrying the OriginAccessControlId and the managed CachingOptimized cache policy 658327ea-f89d-4fab-a63d-7e88639e58f6, Enabled=true; grant cloudfront.amazonaws.com s3:GetObject on the origin bucket conditioned on AWS:SourceArn = the distribution ARN (no s3:ListBucket).
3. In us-east-1 create an S3 log-destination bucket with the AWSLogDeliveryWrite policy for delivery.logs.amazonaws.com, plus a second bucket and an IAM role for a Firehose DirectPut stream with an ExtendedS3DestinationConfiguration; poll firehose DescribeDeliveryStream and record how long DeliveryStreamStatus takes to reach ACTIVE, or that it never does.
4. In us-east-1 call logs PutDeliverySource(resourceArn=<distribution ARN>, logType='ACCESS_LOGS'), PutDeliveryDestination for the S3 bucket ARN (expect type 'S3') and for the stream ARN (expect 'FH'), and CreateDelivery for each with recordFields=['x-edge-request-id','cs-uri-stem','sc-status','x-edge-result-type']; record which call fails to answer.
5. Poll GetDistribution and record how long Status takes to reach 'Deployed', or that it never does.
6. Through the published DomainName issue a GET for the object key (expect 200/Miss), the same GET again (expect 200/Hit) and a GET for an absent key (expect 403/Error), confirming the edge answers at all and each response carries a distinct X-Amz-Cf-Id.
7. Poll both destination buckets for the delivered JSON records and confirm each holds one record per request with exactly the four configured fields and identical S3/Firehose copies per x-edge-request-id.
8. Re-replay cloudfront__firehose__iam__logs__s3.standard-logging-v2-joins-s3-and-firehose-deliveries-on-edge-request-id and confirm it reaches a verdict inside the per-check budget.
