Issue-Source: trace-sweep-divergence
Issue-Trace: rds-event-subscription-mutation-envelopes
Issue-Step: task#6
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: rds-event-subscription-mutation-envelopes
Issue-Shape-Id: com.amazonaws.rds#AmazonRDSv19
Issue-Key: rds|CreateEventSubscription|4xx->4xx|$.ErrorResponse.Error.Message
Issue-Commit: a070d4380c02f514f4a51a90ba0c01e0e2657f3b

# rds CreateEventSubscription invalid-SourceType refusal enumerates four source types AWS does not accept

> _Note: this issue was identified against the code base at commit `a070d4380c02f514f4a51a90ba0c01e0e2657f3b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateEventSubscription

## Description
Cause 1 of 1: the valid-value list the emulator prints inside the CreateEventSubscription invalid-SourceType refusal is a superset of the one AWS serves, so the sentence advertises source types the real service rejects. Fixture rds-event-subscription-mutation-envelopes, step task#6.

AWS: CreateEventSubscription takes an optional SourceType member (Smithy: CreateEventSubscription input member SourceType -> String; the operation models no enum shape for it, so the admissible set lives in the documentation and in the refusal text). The modelled documentation for CreateEventSubscriptionMessage$SourceType states: "Valid Values: db-instance | db-cluster | db-parameter-group | db-security-group | db-snapshot | db-cluster-snapshot | db-proxy | zero-etl | custom-engine-version | blue-green-deployment". When SourceType is outside the accepted set AWS answers HTTP 400 with the query-protocol ErrorResponse envelope and the message (recorded behavior, status and wording taken from the recorded response):

  Invalid event source type. Valid types are 'db-instance', 'db-security-group', 'db-parameter-group', 'db-snapshot', 'db-cluster', 'db-cluster-snapshot', 'custom-engine-version', 'db-proxy', 'blue-green-deployment', 'db-shard-group', 'zero-etl'

Message template: the whole sentence is FIXED text — "Invalid event source type. Valid types are " followed by the service's accepted source-type tokens, each single-quoted and comma-separated, in that order. It interpolates nothing from the request or from emulator state (the rejected value is NOT echoed), so there is no per-run or per-environment part of it: the set of tokens IS the requirement.

Emulator: same HTTP status (400) and same error code, but the message continues past 'zero-etl' with four extra tokens the service does not accept:

  ... 'db-shard-group', 'zero-etl', 'db-cluster-group', 'integration-s3tables', 'db-cluster-group-snapshot', 'data-group'

The only divergence the replay reports for the step is $.ErrorResponse.Error.Message, so the envelope shape and code are right and the admissible-token list is what is wrong.

Why: a client that reads the refusal to discover which source types it may subscribe to is told that 'db-cluster-group', 'integration-s3tables', 'db-cluster-group-snapshot' and 'data-group' are valid. Against AWS a subsequent CreateEventSubscription with any of those is refused with this same 400, so a caller that follows the emulator's advice writes code that fails only against the real service; an assertion on the refusal text (the documented way to pin this validation) fails against the emulator. Hypothesis: the emulator's validator also ACCEPTS those four tokens, since the sentence is normally rendered from the same accepted-set constant the check uses — in that case a subscription on a bogus source type is created here and refused by AWS.

Fix: the CreateEventSubscription handler's SourceType validation in the rds service crate — the accepted-source-type set it tests against and renders into the InvalidParameterValue message must be exactly the service's set (the eleven tokens above, in the order AWS lists them) with the four extra tokens removed, and the same constant must gate acceptance so a value absent from the sentence is also refused. No change to the status or the error code is needed.

Traces: rds-event-subscription-mutation-envelopes#task#6 (CreateEventSubscription, expected 400 / actual 400, $.ErrorResponse.Error.Message value_mismatch). No open issue covers this step: the nearest ones (20261129T033020Z-rds-db-cluster-and-cluster-snapshot-envelopes-drop.md, 20261128T162723Z-rds-6-net-new-causes-the-dbsecuritygroups-in.md, and the Redshift/CloudFormation EventSubscription issue 20261123T033806Z-cloudformation-redshift-an-aws-redshift-eventsubscription-with-a.md) are about other operations and other services.

## Evidence
Fixture rds-event-subscription-mutation-envelopes, step task#6, operation CreateEventSubscription, service rds. Expected status 400, actual status 400 — error code matches; the single diverging key is $.ErrorResponse.Error.Message.

Expected (AWS, recorded):
  "Invalid event source type. Valid types are 'db-instance', 'db-security-group', 'db-parameter-group', 'db-snapshot', 'db-cluster', 'db-cluster-snapshot', 'custom-engine-version', 'db-proxy', 'blue-green-deployment', 'db-shard-group', 'zero-etl'"

Actual (emulator):
  "Invalid event source type. Valid types are 'db-instance', 'db-security-group', 'db-parameter-group', 'db-snapshot', 'db-cluster', 'db-cluster-snapshot', 'custom-engine-version', 'db-proxy', 'blue-green-deployment', 'db-shard-group', 'zero-etl', 'db-cluster-group', 'integration-s3tables', 'db-cluster-group-snapshot', 'data-group'"

Delta: four extra accepted-source-type tokens appended — 'db-cluster-group', 'integration-s3tables', 'db-cluster-group-snapshot', 'data-group'. Fixed text and the first eleven tokens are identical, so nothing per-run or environment-specific is involved.

Model evidence: Smithy CreateEventSubscription input SourceType -> String (no enum); CreateEventSubscriptionMessage$SourceType documentation lists "db-instance | db-cluster | db-parameter-group | db-security-group | db-snapshot | db-cluster-snapshot | db-proxy | zero-etl | custom-engine-version | blue-green-deployment" as the valid values — it does not contain any of the four extra tokens.

## Steps to Reproduce
1. Replay wire fixture rds-event-subscription-mutation-envelopes against the emulator and stop at step task#6.
2. Equivalently, call rds CreateEventSubscription with a SubscriptionName, an SnsTopicArn and a SourceType value outside the accepted set (the fixture's step 6 uses an unrecognized source type).
3. Observe HTTP 400 with the query-protocol ErrorResponse envelope and read $.ErrorResponse.Error.Message.
4. The emulator's sentence ends '... , \'db-shard-group\', \'zero-etl\', \'db-cluster-group\', \'integration-s3tables\', \'db-cluster-group-snapshot\', \'data-group\''; AWS's ends '... , \'db-shard-group\', \'zero-etl\''.
5. Then call CreateEventSubscription with SourceType='data-group' (one of the four extra tokens): AWS refuses it with the same 400; check whether the emulator accepts it, which is the acceptance side of the same constant.
