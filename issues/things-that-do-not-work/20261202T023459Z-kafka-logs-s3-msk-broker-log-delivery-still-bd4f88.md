Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: kafka__logs__s3.msk-broker-logs-reach-cloudwatch-logs-and-s3-while-an-unwired-log-group-stays-empty
Issue-Key: kafka__logs__s3.msk-broker-logs-reach-cloudwatch-logs-and-s3-while-an-unwired-log-group-stays-empty|_invoke#1|Timeout|resp = lam.invoke(FunctionName=fn, InvocationType="RequestResponse",
Issue-Commit: 814223794590206ce66cb4d1a202b821479f5785

# kafka__logs__s3: MSK broker-log delivery still reaches no verdict — the whole per-check budget is spent in cluster/broker bring-up before either destination is read

> _Note: this issue was identified against the code base at commit `814223794590206ce66cb4d1a202b821479f5785`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateCluster

## Description
Cause 1 of 1: a provisioned MSK cluster created with LoggingInfo.BrokerLogs naming a CloudWatch Logs group and an S3 bucket (Firehose explicitly disabled) never gets far enough for either destination to be read — the entire per-check budget is consumed before the first delivery assertion.

AWS: recorded behavior only for the delivery itself; the configuration echo is modeled (kafka CreateCluster accepts LoggingInfo.BrokerLogs with CloudWatchLogs {Enabled:true, LogGroup}, S3 {Enabled:true, Bucket, Prefix} and Firehose {Enabled:false}, and DescribeClusterV2 echoes those three structs back under Provisioned.LoggingInfo.BrokerLogs). The recording shows: the cluster reaches ACTIVE, GetBootstrapBrokers publishes a per-broker PLAINTEXT bootstrap string that accepts TCP and answers the Kafka wire protocol (ApiVersions error_code 0), and once records have been produced, Apache Kafka broker log lines (a log4j level token plus an org.apache.kafka/kafka. logger name) are delivered to the WIRED log group — readable through logs FilterLogEvents — and as gzip objects under the S3 prefix, while a second log group of the same age that LoggingInfo does not name stays empty.
Emulator: the replay reaches no verdict at all — the suite reports only "Check timed out after 60.0s". None of the check's own bring-up waits (Lambda executor active, cluster ACTIVE, bootstrap publication, data-plane acceptance up to 900 s, first log event) had completed, so the BrokerLogs echo, the CloudWatch Logs delivery, the S3 object delivery and the unwired-group absence are all unmeasured. Hypothesis: MSK bring-up (ACTIVE plus a bootstrap endpoint that actually accepts Kafka traffic) does not settle inside a client-sized budget, the shape of the kafka bring-up issues already open.
Why: a client that wires broker logs to CloudWatch Logs and S3 gets neither the configuration echo it reads back nor any log line, and cannot distinguish "not yet delivered" from "never delivered" — every observability or audit workflow built on MSK broker logs silently stalls instead of failing.
Fix: the kafka cluster lifecycle (CreateCluster -> ACTIVE and GetBootstrapBrokers endpoint readiness) and the broker-log delivery behind it, which must publish Apache-Kafka-formatted lines to the wired CloudWatch Logs group and gzip objects under the S3 prefix while leaving an unwired group empty.
Traces: kafka__logs__s3.msk-broker-logs-reach-cloudwatch-logs-and-s3-while-an-unwired-log-group-stays-empty. Open issues describing the same cause that the report does NOT mark as owning this check's current replay key: 20261201T135845Z-kafka-logs-s3-msk-broker-log-delivery-reaches.md, 20261129T191834Z-kafka-logs-s3-msk-broker-log-delivery-still.md, 20261120T141649Z-kafka-logs-s3-the-msk-broker-log-delivery-3d9d0a.md and 20261118T131546Z-kafka-logs-s3-the-msk-broker-log-delivery--r2.md — the check is still failing and is re-filed here with the key the current replay produced.

## Evidence
Replay output (simparity-behavioral-aws-v1, section ### kafka__logs__s3):
  [mismatch] kafka__logs__s3.msk-broker-logs-reach-cloudwatch-logs-and-s3-while-an-unwired-log-group-stays-empty
  Error: Check timed out after 60.0s

Expected (AWS): after CreateCluster with LoggingInfo.BrokerLogs = {CloudWatchLogs:{Enabled:true,LogGroup:<wired>}, S3:{Enabled:true,Bucket:<bucket>,Prefix:<prefix>}, Firehose:{Enabled:false}}, DescribeClusterV2 echoes those structs, GetBootstrapBrokers yields a per-broker PLAINTEXT endpoint answering ApiVersions with error_code 0, logs FilterLogEvents on <wired> returns Apache Kafka broker lines, gzip broker-log objects appear under <bucket>/<prefix>, and the unwired log group stays empty.
Actual (emulator): no destination is ever read; the only detail the replay carries is the timeout, with bring-up still pending. Bucket, group and cluster names are per-run values.

## Steps to Reproduce
1. Build and boot the emulator from this checkout (kafka, logs and s3 are bootstrapped and serving).
2. Create the in-VPC executor (VPC, two subnets in distinct AZs, self-referencing SG on tcp/9092, Lambda with VpcConfig) and prove it runs inside the VPC.
3. logs CreateLogGroup twice under /aws/vendedlogs/ (one wired, one left unwired); s3 CreateBucket.
4. kafka CreateCluster (provisioned, 2 brokers, PLAINTEXT/unauthenticated, kafka.t3.small, 3.9.x) with LoggingInfo.BrokerLogs naming the wired group, the bucket+prefix, and Firehose Enabled=false.
5. Poll DescribeClusterV2 to ACTIVE and assert the BrokerLogs echo; GetBootstrapBrokers; probe ApiVersions from the in-VPC Lambda; create a topic and produce records.
6. Read logs FilterLogEvents on the wired group for a Kafka log line, list the S3 prefix for a gzip broker-log object, and confirm the unwired group holds no events. Observe that steps 5-6 are never reached inside the budget.
7. Equivalently: re-replay kafka__logs__s3.msk-broker-logs-reach-cloudwatch-logs-and-s3-while-an-unwired-log-group-stays-empty.
