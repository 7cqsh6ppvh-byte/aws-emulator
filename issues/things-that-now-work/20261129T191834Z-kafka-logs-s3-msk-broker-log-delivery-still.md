Issue-Severity: HIGH
Issue-Commit: 5f2a13023bdab07e8341a01264bf2e15fd5b14aa

# kafka__logs__s3: MSK broker-log delivery still reaches no verdict — the whole per-check budget is spent before any destination is read

> _Note: this issue was identified against the code base at commit `5f2a13023bdab07e8341a01264bf2e15fd5b14aa`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateCluster

## Description
One root cause (Cause 1 of 1), grounded in a failing check the replay report binds to no open issue.

Cause 1 of 1: a provisioned MSK cluster created with LoggingInfo.BrokerLogs never becomes observable inside a client-sized budget, so nothing about broker-log delivery is measured at all — not the wired CloudWatch Logs group, not the S3 prefix, not the unwired group staying empty. Failing check: kafka__logs__s3.msk-broker-logs-reach-cloudwatch-logs-and-s3-while-an-unwired-log-group-stays-empty.

AWS: Smithy (services/service-com-amazonaws-kafka-kafka) models LoggingInfo with required member BrokerLogs, and BrokerLogs with CloudWatchLogs{Enabled required, LogGroup}, S3{Enabled required, Bucket, Prefix} and Firehose; the model declares the destinations but says nothing about timing, so the latency is recorded behavior only. Against real AWS the scenario completes end to end: CreateCluster (KafkaVersion 3.9.x, NumberOfBrokerNodes a multiple of the client-subnet count, kafka.t3.small, PLAINTEXT/unauthenticated, LoggingInfo.BrokerLogs{CloudWatchLogs:{Enabled:true, LogGroup:<wired group>}, S3:{Enabled:true, Bucket:<bucket>, Prefix:<prefix>}, Firehose:{Enabled:false}}) answers State 'CREATING'; DescribeClusterV2 then reports State 'ACTIVE' and echoes that BrokerLogs struct verbatim; GetBootstrapBrokers publishes a non-empty BootstrapBrokerString whose endpoints accept TCP on 9092 and answer a hand-framed ApiVersions request with error_code 0 advertising api keys 0/3/19/32; and after a topic is created and records produced, real Apache Kafka broker log lines appear as events in the wired log group and as non-empty objects under the declared S3 prefix, while a log group never named in LoggingInfo receives no events and no streams.
Emulator: the check is killed by the harness — the only detail the replay carries is `Error: Check timed out after 60.0s`. No step-level assertion is reached, so no destination is ever read and no verdict is produced: the emulator makes no observable progress through CreateCluster -> ACTIVE -> published bootstrap endpoint -> served data plane -> delivered broker logs within a client's budget. Hypothesis (neither the model nor the recording states where it stalls): the budget is consumed by one of the first observable waits — DescribeClusterV2 never reporting 'ACTIVE', GetBootstrapBrokers never publishing a usable BootstrapBrokerString, or the advertised endpoint never accepting/serving Kafka — each of which other open kafka issues report for other checks (20261121T133835Z-kafka-msk-getbootstrapbrokers-advertises-an-unserved-host-and-createcluster.md, 20261125T225220Z-kafka-msk-bring-up-never-completes-inside-a-client.md, 20261128T060726Z-kafka-getbootstrapbrokers-advertises-raw-ip-literals-instead-of-per.md). An emulator is not real hardware: these transitions must settle in a client's working budget, not in MSK's 20-40 minute provisioning window.
Why: a client cannot verify that MSK honours the destinations it declared in LoggingInfo — the whole broker-logs feature is unobservable. A cluster that accepted LoggingInfo and delivers nothing is indistinguishable from one that is merely still coming up, and any runbook, alarm or log pipeline built on broker logs reaching CloudWatch Logs or S3 silently never fires.
Fix: the kafka (MSK) cluster state machine and its data plane — the CREATING -> ACTIVE lifecycle, GetBootstrapBrokers endpoint publication and the listener it advertises, and the broker-log delivery path that must write broker log lines to the CloudWatch Logs group and the S3 bucket/prefix named in LoggingInfo.BrokerLogs and to nowhere else.
Related open issues, which the replay report does NOT bind to this failure (they do not carry this run's replay key) and which therefore do not cover it: 20261118T131546Z-kafka-logs-s3-the-msk-broker-log-delivery--r2.md and 20261120T141649Z-kafka-logs-s3-the-msk-broker-log-delivery-3d9d0a.md. If the same root cause is addressed there, re-replay this check to confirm.
Traces: kafka__logs__s3.msk-broker-logs-reach-cloudwatch-logs-and-s3-while-an-unwired-log-group-stays-empty.

## Evidence
Replay of suite simparity-behavioral-aws-v1 against this checkout: kafka__logs__s3 0/1 (0%), 1 failed (overall 1077/1450).

### kafka__logs__s3
[mismatch] kafka__logs__s3.msk-broker-logs-reach-cloudwatch-logs-and-s3-while-an-unwired-log-group-stays-empty
Error: Check timed out after 60.0s

Expected (AWS): the run proceeds past DescribeClusterV2 State 'ACTIVE' with BrokerLogs echoed as declared (CloudWatchLogs.Enabled true and LogGroup = the wired group, S3.Bucket/Prefix = the declared bucket/prefix, Firehose.Enabled false), past a non-empty BootstrapBrokerString from GetBootstrapBrokers whose endpoint accepts TCP and answers ApiVersions with error_code 0, and then asserts that Apache Kafka broker log lines (a log4j level token AND a kafka logger name) appear as events in the wired log group and inside a non-empty object under the declared S3 prefix, while the unwired log group holds no events and no streams.
Actual (emulator): no assertion is reached at all before the harness terminates the check — no cluster state read, no bootstrap endpoint, no served Kafka request, no delivered log event, no S3 object.

Per-run values are not requirements: the 60 s figure is this run's harness budget, and the cluster name, bucket name, log-group names, topic name and S3 prefix are generated per run. The requirement is that a cluster created with LoggingInfo reaches ACTIVE, publishes a bootstrap endpoint that answers Kafka, and delivers broker logs to exactly the declared destinations within a client's budget.

## Steps to Reproduce
1. Boot the emulator from this checkout and run suite simparity-behavioral-aws-v1; observe kafka__logs__s3.msk-broker-logs-reach-cloudwatch-logs-and-s3-while-an-unwired-log-group-stays-empty end as 'Check timed out'.
2. Minimal reproduction: logs:CreateLogGroup twice (one 'wired', one 'unwired'); s3:CreateBucket.
3. kafka:CreateCluster with two brokers (one per client subnet), kafka.t3.small, KafkaVersion 3.9.x, EncryptionInTransit.ClientBroker=PLAINTEXT, ClientAuthentication.Unauthenticated.Enabled=true and LoggingInfo.BrokerLogs {CloudWatchLogs:{Enabled:true, LogGroup:<wired>}, S3:{Enabled:true, Bucket:<bucket>, Prefix:<prefix>}, Firehose:{Enabled:false}}. Expect State 'CREATING'.
4. Poll DescribeClusterV2 for State: expect 'ACTIVE' within seconds on an emulator, and Provisioned.LoggingInfo.BrokerLogs to echo exactly what step 3 passed. Time how long it takes.
5. GetBootstrapBrokers: expect a non-empty BootstrapBrokerString; connect to it on 9092 and send a hand-framed ApiVersions (api key 18) request — expect error_code 0 and api keys 0, 3, 19 and 32 advertised.
6. Create a topic with 3 partitions (replication 2), produce ~20 records, then: logs:FilterLogEvents on the wired group (expect broker log events carrying a log4j level and a kafka logger name), s3:ListObjectsV2 under the prefix (expect at least one NON-EMPTY object whose decoded body contains such a line), logs:FilterLogEvents and logs:DescribeLogStreams on the unwired group (expect no events and no streams).
7. Re-replay the check; it must reach those assertions instead of being killed at its budget.
