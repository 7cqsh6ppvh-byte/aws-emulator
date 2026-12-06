Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: lambda__mq.e2e-rabbitmq-esm-absent-queue-delivers-nothing-lifecycle
Issue-Key: lambda__mq.e2e-rabbitmq-esm-absent-queue-delivers-nothing-lifecycle|_poll#7|Timeout|return last
Issue-Commit: 6ec64cd7b93fdb7e891be276008a322bd4f2b7a6

# lambda__mq: the RabbitMQ event-source-mapping lifecycle reaches no verdict — the mapping never records the connect failure and the scenario is cut off at the 60 s budget

> _Note: this issue was identified against the code base at commit `6ec64cd7b93fdb7e891be276008a322bd4f2b7a6`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetEventSourceMapping

## Description
One net-new root cause.

Cause 1 of 1: An Amazon MQ (RabbitMQ) event source mapping that polls a queue nobody declared on the broker produces no observable lifecycle at all, so the whole deploy/solve/cleanup/destroy scenario never progresses and the harness kills it. Failing check: lambda__mq.e2e-rabbitmq-esm-absent-queue-delivers-nothing-lifecycle.

AWS: Smithy (com.amazonaws.lambda): EventSourceMappingConfiguration carries LastProcessingResult ("The result of the event source mapping's last processing attempt"), State ("Creating, Enabling, Enabled, Disabling, Disabled, Updating, or Deleting") and Queues ("(Amazon MQ) The name of the Amazon MQ broker destination queue to consume", @length 1..1); GetEventSourceMapping/ListEventSourceMappings return that shape, and ListEventSourceMappings filters by EventSourceArn. Recorded behavior (the check's measured notes, taken against real AWS): a RabbitMQ mapping created by CloudFormation goes Creating -> Enabled and then records LastProcessingResult exactly "PROBLEM: Failed to connect with event source." — that is the full fixed text of this error class, it carries no variable part — and keeps that record indefinitely while State stays "Enabled" (nothing disables it). On the same recording DescribeBroker reports EngineType "RabbitMQ" for a broker created with EngineType "RABBITMQ" (the response spelling, not the request enum), the broker's BrokerInstances[0].ConsoleURL serves the RabbitMQ management API (GET /api/queues/<vhost> -> 200 with the vhost's queue list, GET /api/queues/<vhost>/<queue> -> 404 for a queue never declared, GET /api/connections -> [] while no consumer can bind, PUT /api/queues/<vhost>/<queue> -> 201, POST /api/exchanges/<vhost>/amq.default/publish -> {"routed": true}), the function is never invoked so /aws/lambda/<FunctionName> does not exist, and once the queue is declared the same still-Enabled mapping delivers the published message, with the handler keyed by rmqMessagesByQueue['<queue>::<vhost>'].

Emulator: the check reaches no verdict — it is cut off with "Check timed out after 60.0s" and no phase of (deploy, solve, cleanup, destroy) completes. Nothing in the scenario's gating sequence becomes observable inside the budget: the gate is a poll of GetEventSourceMapping(UUID=<stack output EventSourceMappingId>) every 10 s for a LastProcessingResult beginning with "PROBLEM", which never appears, so the deploy phase never finishes and every later fact (mapping State/Queues/FunctionArn, the broker's management-API answers, the absent log group, the post-declare delivery) is never exercised at all.

Why: a client that models an Amazon MQ consumer on the documented behavior cannot see the only durable signal AWS gives for a misconfigured RabbitMQ source. Against the emulator GetEventSourceMapping never reports a processing result, so operator tooling and runbooks that key on LastProcessingResult == "PROBLEM: Failed to connect with event source." (dashboards, alarms, CI assertions, the whole diagnose-then-declare-the-queue workflow) hang or conclude the mapping is healthy; and because no delivery ever happens, "the function was never invoked" cannot be distinguished from "the function can never be invoked".

Fix: the Lambda event-source-mapping poller/state machine for the Amazon MQ source type — the component that advances a mapping from Creating to Enabled and writes LastProcessingResult/State/StateTransitionReason into the mapping record that GetEventSourceMapping and ListEventSourceMappings serialize, plus the RabbitMQ broker-side management API and queue delivery path the mq broker resource must serve for the positive control.

Traces: lambda__mq.e2e-rabbitmq-esm-absent-queue-delivers-nothing-lifecycle (mismatch, "Check timed out after 60.0s"). Related but not covering this: open issues 20261130T074948Z-lambda-sqs-stepfunctions-an-enabled-sqs-event-source--r2.md and 20261130T221842Z-kafka-lambda-an-msk-event-source-mapping-still.md describe the SQS and MSK source types; this is the Amazon MQ/RabbitMQ source type and its LastProcessingResult record.

## Evidence
Failing check lambda__mq.e2e-rabbitmq-esm-absent-queue-delivers-nothing-lifecycle, verdict mismatch.

Expected (real-AWS recording the check encodes):
- GetEventSourceMapping(UUID) -> LastProcessingResult == "PROBLEM: Failed to connect with event source." (fixed text, no variable parts) with State == "Enabled"; measured ~75 s after creation and stable thereafter.
- ListEventSourceMappings(EventSourceArn=<broker ARN>) -> exactly 1 mapping, UUID == the stack's EventSourceMappingId, FunctionArn == the stack's FunctionArn, Queues == [<QueueName>] (values come from the request/stack, not from any one run).
- DescribeBroker(BrokerId) -> BrokerState "RUNNING", EngineType "RabbitMQ".
- Broker management API: GET /api/queues/<vhost> -> 200; GET /api/queues/<vhost>/<queue> -> 404; GET /api/connections -> []; PUT /api/queues/<vhost>/<queue> -> 201; POST /api/exchanges/<vhost>/amq.default/publish -> {"routed": true}; DELETE of the declared queue -> 204.
- /aws/lambda/<FunctionName> absent before the fix; after publish a log line "Queue: <QueueName>::<vhost> Message: <marker>".

Actual (emulator): no assertion is ever reached. The run ends with
  Error: Check timed out after 60.0s
and no phase of PHASES = (deploy, solve, cleanup, destroy) reports PASS. The deploy phase's gate — _poll(lambda: lam.get_event_source_mapping(UUID=...), lambda m: m.get("LastProcessingResult","").startswith("PROBLEM"), timeout_s=300, interval_s=10) — never satisfies its predicate, so the mapping's connect failure is never recorded.

## Steps to Reproduce
1. Build and boot the emulator, then replay check lambda__mq.e2e-rabbitmq-esm-absent-queue-delivers-nothing-lifecycle.
2. Manually: CreateStack from the check's inlined template deployments/rabbitmq-consumer-absent-queue/template.json (Capabilities=[CAPABILITY_NAMED_IAM]; a SecretsManager generated secret, an AWS::AmazonMQ::Broker with EngineType RABBITMQ / EngineVersion 3.13 / SINGLE_INSTANCE, an IAM role, a nodejs20.x AWS::Lambda::Function, and an AWS::Lambda::EventSourceMapping with Queues=[testQueue], BatchSize=1 and SourceAccessConfigurations BASIC_AUTH=<secret> + VIRTUAL_HOST=/), and wait for CREATE_COMPLETE.
3. Call mq DescribeBroker(BrokerId=<stack output BrokerId>) and observe BrokerState/EngineType.
4. Poll lambda GetEventSourceMapping(UUID=<stack output EventSourceMappingId>) every 10 s for up to 300 s and read LastProcessingResult and State: AWS reaches State "Enabled" with LastProcessingResult "PROBLEM: Failed to connect with event source."; the emulator never produces a PROBLEM result, so the poll never returns.
5. Also call lambda ListEventSourceMappings(EventSourceArn=<broker ARN>) and the broker ConsoleURL's /api/queues/<vhost>, /api/queues/<vhost>/testQueue, /api/connections to see whether the broker-side facts the scenario depends on are served at all.
