Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: kafka__logs__s3.msk-broker-logs-reach-cloudwatch-logs-and-s3-while-an-unwired-log-group-stays-empty
Issue-Key: kafka__logs__s3.msk-broker-logs-reach-cloudwatch-logs-and-s3-while-an-unwired-log-group-stays-empty|_invoke#1|Timeout|return out
Issue-Commit: 98207fefd2e845745863a495f6d0ac9b0d30896b

# kafka__logs__s3: MSK broker-log delivery reaches no verdict — the per-check budget is spent before either destination is read

> _Note: this issue was identified against the code base at commit `98207fefd2e845745863a495f6d0ac9b0d30896b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateCluster

## Description
Cause 1 of 1: a provisioned MSK cluster created with LoggingInfo.BrokerLogs naming a CloudWatch Logs group and an S3 bucket (Firehose explicitly disabled) never gets far enough for either destination to be read: the whole per-check budget is spent in bring-up. Failing check: kafka__logs__s3.msk-broker-logs-reach-cloudwatch-logs-and-s3-while-an-unwired-log-group-stays-empty.

AWS: CreateCluster accepts LoggingInfo.BrokerLogs with CloudWatchLogs {Enabled:true, LogGroup:<group>}, S3 {Enabled:true, Bucket:<bucket>, Prefix:<prefix>} and Firehose {Enabled:false}; the cluster is reported CREATING and later ACTIVE, DescribeClusterV2 echoes exactly those three destination structs back (Provisioned.LoggingInfo.BrokerLogs), GetBootstrapBrokers publishes a per-broker PLAINTEXT bootstrap string that accepts TCP and serves the Kafka wire protocol (ApiVersions error_code 0 advertising api keys 0/3/19/32), and INFO-level Apache Kafka broker log lines are then delivered to the WIRED log group (readable at the consumer through logs FilterLogEvents) and as gzip objects under the S3 prefix, while a second log group of the same age that LoggingInfo does not name stays empty. Recorded behavior only for the delivery latency: the recording shows the destinations receiving broker log lines once the cluster is ACTIVE and has been produced to.

Emulator: the replay reaches no verdict — the suite reports only "Check timed out after 60.0s" with no destination ever read. The check's own bring-up waits (Lambda executor Active up to 300s, cluster ACTIVE up to 2700s, bootstrap publication up to 300s, data-plane acceptance up to 900s, first log event up to its own window) are all still pending when the per-check budget expires, so the three DescribeClusterV2 echo assertions, the CloudWatch Logs delivery, the S3 object delivery and the unwired-group absence are all unmeasured. Hypothesis: the emulator's MSK bring-up (ACTIVE plus a bootstrap endpoint that actually accepts Kafka traffic) does not settle inside a client-sized budget, which is the same shape as the kafka bring-up issues already open.

Why: a client that wires broker logs to CloudWatch Logs and S3 gets neither the configuration echo it reads back nor any log line, and cannot distinguish "logging not yet delivered" from "logging never delivered"; any observability or audit workflow built on MSK broker logs is unusable and silently stalls instead of failing.

Fix: the kafka cluster lifecycle (CreateCluster → ACTIVE and GetBootstrapBrokers endpoint readiness) and the broker-log delivery that must publish Apache-Kafka-formatted INFO lines to the wired CloudWatch Logs group and gzip objects to the S3 prefix while leaving an unwired group empty. Open issues that look similar but do not carry this check's replay key: 20261118T131546Z-kafka-logs-s3-the-msk-broker-log-delivery--r2.md, 20261120T141649Z-kafka-logs-s3-the-msk-broker-log-delivery-3d9d0a.md and 20261129T191834Z-kafka-logs-s3-msk-broker-log-delivery-still.md — the check is still failing and is not marked owned by any of them.

Traces: kafka__logs__s3.msk-broker-logs-reach-cloudwatch-logs-and-s3-while-an-unwired-log-group-stays-empty (mismatch, timed out after 60.0s).

## Evidence
Expected: after CreateCluster with LoggingInfo.BrokerLogs = {CloudWatchLogs:{Enabled:true,LogGroup:<wired>}, S3:{Enabled:true,Bucket:<bucket>,Prefix:<prefix>}, Firehose:{Enabled:false}}, DescribeClusterV2 echoes those structs, GetBootstrapBrokers yields a per-broker PLAINTEXT endpoint that answers ApiVersions with error_code 0, logs FilterLogEvents on <wired> returns Apache Kafka INFO broker lines, gzip broker-log objects appear under <bucket>/<prefix>, and the second, unwired log group stays empty.
Actual: no destination is ever read — suite reports "[mismatch] kafka__logs__s3.msk-broker-logs-reach-cloudwatch-logs-and-s3-while-an-unwired-log-group-stays-empty / Error: Check timed out after 60.0s". Bring-up consumes the entire budget, so every assertion above is unmeasured.

## Steps to Reproduce
1. Create the in-VPC executor (VPC, two subnets in distinct AZs, self-referencing SG on tcp/9092, Lambda with VpcConfig) and prove it runs inside the VPC.
2. logs CreateLogGroup twice under /aws/vendedlogs/ (one to be wired, one left unwired); s3 CreateBucket.
3. kafka CreateCluster (provisioned, 2 brokers, PLAINTEXT/unauthenticated) with LoggingInfo.BrokerLogs naming the wired group, the bucket+prefix, and Firehose Enabled=false.
4. Poll DescribeClusterV2 to ACTIVE, assert the BrokerLogs echo, GetBootstrapBrokers, probe ApiVersions from the in-VPC Lambda, produce records.
5. Read logs FilterLogEvents on the wired group for a Kafka INFO line, list the S3 prefix for a gzip broker-log object, and confirm the unwired group holds no events. Observe the check never reaches step 4/5 inside the budget.
