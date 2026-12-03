Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: events__rds__sqs.xsvc-rds-1-near-miss-rules-not-delivered-after-matching-rule-receives
Issue-Key: events__rds__sqs.xsvc-rds-1-near-miss-rules-not-delivered-after-matching-rule-receives|_receive#23|Timeout|msgs = sqs.receive_message(QueueUrl=url, MaxNumberOfMessages=10,
Issue-Commit: ed8aa7fdc022956269d7f44f7bc1b42b31a11367

# events__rds__sqs: the RDS near-miss event-pattern scenario still reaches no verdict — no aws.rds "RDS DB Instance Event" is ever delivered to a matching EventBridge rule's SQS target

> _Note: this issue was identified against the code base at commit `ed8aa7fdc022956269d7f44f7bc1b42b31a11367`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
RebootDBInstance

## Description
One cause.

Cause 1 of 1: the RDS DB-instance lifecycle / RDS->EventBridge publication span never settles inside a client-sized poll, so the whole negative-delivery (near-miss event-pattern) scenario is killed before a single assertion is evaluated. Failing check ids for this cause: events__rds__sqs.xsvc-rds-1-near-miss-rules-not-delivered-after-matching-rule-receives.

Note on history: this exact symptom has been filed and marked fixed several times already (most recently 20261127T143715Z-events-rds-sqs-rds-db-instance-events-never-reach-a-matching.md, and before it 20261126T215914Z-events-rds-sqs-the-rds-near-miss-event.md, 20261118T150346Z-events-rds-sqs-the-rds-reboot-event-never.md, 20261114T053944Z-events-rds-sqs-the-rds-near-miss-eventbridge.md). The check is no longer OWNED by any open issue and it still does not reach a verdict, so the behavior those fixes claimed to deliver is not present. The failure is a non-termination, not a refusal: every call the check makes before the stall is accepted.

AWS:      Smithy (rds): RebootDBInstance -> RebootDBInstanceResult{DBInstance}, refusing only with DBInstanceNotFoundFault (404, awsQueryError code DBInstanceNotFound), InvalidDBInstanceStateFault (400, InvalidDBInstanceState) or KMSKeyNotAccessibleFault (400, KMSKeyNotAccessibleFault); DescribeDBInstances -> DBInstanceMessage{DBInstances[]} with DBInstance.DBInstanceStatus, refusing only with DBInstanceNotFoundFault. The event emission itself is recorded behavior only (the Smithy model says nothing about the EventBridge envelope): on AWS a CreateDBInstance settles to DescribeDBInstances[].DBInstanceStatus == "available", and a reboot of an available instance publishes one event on the account's DEFAULT EventBridge bus with source "aws.rds", detail-type "RDS DB Instance Event" and detail {EventID: "RDS-EVENT-0006", SourceArn: the rebooted instance's ARN (arn:<partition>:rds:<region>:<account>:db:<db-id>), Date: the event time}. A rule whose EventPattern matches those fields exactly delivers that envelope to its SQS target; rules differing in exactly one field (EventID, SourceArn or detail-type) receive nothing, and their queues report ApproximateNumberOfMessages "0" / ApproximateNumberOfMessagesNotVisible "0". The ARN, db-id, region, account and Date above are template slots filled from the request and the service's state, not literal values.

Emulator: the check produces no verdict at all. The replay detail is only "Error: Check timed out after 60.0s". The two places the check body can block both carry budgets far larger than the harness cap: _wait_available() polls DescribeDBInstances every 2 s for up to 1200 s for DBInstanceStatus == "available", and _await_post() polls ReceiveMessage for up to 600 s for the first RDS-EVENT-0006 dated at/after the reboot's server Date. Whichever never completes consumes the whole budget, so the emulator's answer is "no progress" rather than a wrong field value. Hypothesis: either the created DB instance never transitions to DBInstanceStatus "available" (the reboot is then never reached), or RebootDBInstance is accepted but no "RDS DB Instance Event" is ever put on the default bus, so the exactly-matching rule's queue stays empty.

Why:      a client that routes RDS lifecycle events through EventBridge — the documented way to react to DB availability, reboot, failover and maintenance — receives nothing: its rules look healthy and its queues stay permanently empty, and a caller that creates a DB instance and polls for "available" with a normal client timeout never sees the instance become usable. Because the positive control never fires, no claim about RDS event-pattern precision (wrong EventID, wrong SourceArn, wrong detail-type) can be attributed to the pattern either.

Fix:      the rds DB-instance lifecycle state machine that owns the create/reboot status transitions reported by DescribeDBInstances, and the rds -> EventBridge notification publication path that must emit the aws.rds "RDS DB Instance Event" (EventID RDS-EVENT-0006) onto the default bus when RebootDBInstance completes. Both asynchronous spans must settle inside a client-sized poll rather than an AWS-wall-clock one.

Traces:   events__rds__sqs.xsvc-rds-1-near-miss-rules-not-delivered-after-matching-rule-receives (the only failing check in this service group that is neither ALREADY FILED nor OWNED by an open issue).

## Evidence
Expected (AWS): create_db_instance -> describe_db_instances eventually reports DBInstanceStatus "available"; reboot_db_instance answers 200 with the DBInstance envelope; within the delivery budget the exactly-matching rule's SQS queue receives one envelope with source "aws.rds", detail-type "RDS DB Instance Event", detail.EventID "RDS-EVENT-0006", detail.SourceArn equal to the rebooted instance's ARN and detail.Date at/after the reboot; the three near-miss rules' queues report ApproximateNumberOfMessages "0" and ApproximateNumberOfMessagesNotVisible "0"; after each near-miss rule is repaired to the matching pattern, a second reboot delivers to those same queues.

Actual (emulator, suite report): [mismatch] events__rds__sqs.xsvc-rds-1-near-miss-rules-not-delivered-after-matching-rule-receives with detail "Error: Check timed out after 60.0s". No assertion in the check body is reached, no DBInstanceStatus value and no delivered envelope are ever observed. No HTTP status or error code diverges on any individual call — the divergence is that the instance-available transition and/or the aws.rds event publication never happens.

## Steps to Reproduce
1. sts GetCallerIdentity to get <account>; derive db_arn = arn:<partition>:rds:<region>:<account>:db:<db-id>.
2. events PutRule R_match with EventPattern {"source":["aws.rds"],"detail-type":["RDS DB Instance Event"],"detail":{"EventID":["RDS-EVENT-0006"],"SourceArn":[db_arn]}}, State ENABLED; create an SQS queue, set a queue Policy allowing events.amazonaws.com sqs:SendMessage scoped to the rule ARN, and PutTargets the queue ARN.
3. Repeat step 2 for three near-miss rules differing from R_match in exactly one field: EventID "RDS-EVENT-0087"; SourceArn <db_arn>-absent; detail-type "RDS DB Snapshot Event".
4. Create a VPC with two subnets in two AZs that offer postgres db.t4g.micro, an rds DBSubnetGroup over them, then rds CreateDBInstance <db-id> (postgres, db.t4g.micro, AllocatedStorage 20, MultiAZ false, BackupRetentionPeriod 0).
5. Poll rds DescribeDBInstances <db-id> every 2 s for DBInstanceStatus == "available" and observe whether it ever reports "available".
6. Call rds RebootDBInstance <db-id>, take the response's HTTP Date header as the cutoff, then poll ReceiveMessage on R_match's queue for an envelope whose detail.EventID is "RDS-EVENT-0006" and whose detail.Date is at/after the cutoff. Observe that none arrives.
7. The polls exhaust the 60 s replay budget and the check is killed with "Check timed out after 60.0s", so none of its near-miss or repair assertions is evaluated.
Replay: events__rds__sqs.xsvc-rds-1-near-miss-rules-not-delivered-after-matching-rule-receives.
