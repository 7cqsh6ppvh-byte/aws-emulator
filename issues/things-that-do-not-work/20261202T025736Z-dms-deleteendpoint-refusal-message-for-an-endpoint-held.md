Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: dms.endpoint-delete-refused-while-a-replication-config-uses-it
Issue-Shape-Id: com.amazonaws.databasemigrationservice#AmazonDMSv20160101
Issue-Key: dms.endpoint-delete-refused-while-a-replication-config-uses-it|run#28|AssertionError|assert in_use == expected, (
Issue-Commit: d4327fdf22974368eef4b3ea8f1ecf49649a0ef9

# dms DeleteEndpoint refusal message for an endpoint held by a ReplicationConfig does not match AWS

> _Note: this issue was identified against the code base at commit `d4327fdf22974368eef4b3ea8f1ecf49649a0ef9`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DeleteEndpoint

## Description
Cause 1 of 1: DeleteEndpoint refuses an endpoint that a DMS Serverless replication configuration still names, but words the refusal with its own sentence instead of AWS's.

AWS: Smithy (services/service-com-amazonaws-databasemigrationservice-amazondmsv20160101/smithy-model/com-amazonaws-databasemigrationservice-amazondmsv20160101.json) models DeleteEndpoint with errors InvalidResourceStateFault (HTTP 400, "The resource is in a state that prevents it from being used for database migration") and ResourceNotFoundFault; the model does not state the message text, so this is recorded behavior only. The recording shows that deleting an endpoint which a replication config references is refused with HTTP 400, error code `InvalidResourceStateFault` and the message `Endpoint '<arn>' is part of one or more ReplicationConfigs.` — the fixed text is `Endpoint '` ... `' is part of one or more ReplicationConfigs.`, and the only variable part is the single-quoted ARN of the endpoint named by the request's `EndpointArn`. Notably AWS names neither the holding config's ARN nor a count. The endpoint also survives the refusal and still reads back from DescribeEndpoints, which the emulator does do.

Emulator: the same request is refused with the right code (`InvalidResourceStateFault`) but a different message, built in the handler: `endpoint <endpoint-arn> is used by replication config <config-arn>, and all replication configs associated with the endpoint must be deleted before you can delete the endpoint`. It lowercases `endpoint`, leaves the ARN unquoted, adds the holder config's ARN, and replaces AWS's `is part of one or more ReplicationConfigs.` sentence with a borrowed paraphrase of the replication-task sentence. (The replication-task branch of the same refusal is not covered by a failing check and is not part of this report.)

Why: a client that matches on, logs, or surfaces the refusal text — or that parses the message to tell the config-holder case from the task-holder case — sees a sentence AWS never emits. Tests and operator tooling keyed on AWS's documented wording fail against the emulator even though the status and error code are right, and the emulator leaks a resource ARN AWS deliberately does not disclose in this message.

Fix: the DeleteEndpoint handler's refusal construction — the replication-config holder branch in services/service-com-amazonaws-databasemigrationservice-amazondmsv20160101/src/ops/delete_endpoint.rs must emit AWS's fixed sentence with the request's EndpointArn single-quoted as its only variable part, rather than the shared `Holder{resource,plural,arn}` template.

Traces: dms.endpoint-delete-refused-while-a-replication-config-uses-it (the check creates a subnet group, two endpoints and a replication config naming both, then calls DeleteEndpoint on the source endpoint and compares (code, masked message) against ('InvalidResourceStateFault', "Endpoint '<arn>' is part of one or more ReplicationConfigs.")). Handler source: src/ops/delete_endpoint.rs lines 196-202 (message format) and 227-237 (Holder template).

Not covered by any open issue: the open dms issues concern CreateReplicationSubnetGroup's response, instance-profile responses, and the StartReplicationTaskAssessmentRun / CreateDataProvider stubs.

## Evidence
Failing check dms.endpoint-delete-refused-while-a-replication-config-uses-it, assertion at line 288:

AssertionError: deleting an endpoint a config uses gave ('InvalidResourceStateFault', 'endpoint <arn> is used by replication config arn:aws:dms:us-west-2:000000000000:replication-config:X750OQCYH1QJS1OBXJH4X25F19, and all replication configs associated with the endpoint must be deleted before you can delete the endpoint'), expected ('InvalidResourceStateFault', "Endpoint '<arn>' is part of one or more ReplicationConfigs.")

Expected (AWS, recorded): HTTP 400, Code=InvalidResourceStateFault, Message="Endpoint '<endpoint-arn>' is part of one or more ReplicationConfigs." — fixed text with the request's EndpointArn single-quoted as the only variable part (the ARN and the config id shown above are per-run values, not part of the requirement).

Actual (emulator): HTTP 400, Code=InvalidResourceStateFault, Message="endpoint <endpoint-arn> is used by replication config <config-arn>, and all replication configs associated with the endpoint must be deleted before you can delete the endpoint".

Emulator source, services/service-com-amazonaws-databasemigrationservice-amazondmsv20160101/src/ops/delete_endpoint.rs:196-202:
            return Err(invalid_state(format!(
                "endpoint {} is used by {} {}, and all {} associated with the endpoint must \
                 be deleted before you can delete the endpoint",
                endpoint.arn, holder.resource, holder.arn, holder.plural
            )));

## Steps to Reproduce
1. Create a replication subnet group with two subnets in a VPC.
2. Create two DMS endpoints (a source and a target).
3. CreateReplicationConfig with ReplicationConfigIdentifier, SourceEndpointArn=<source>, TargetEndpointArn=<target>, ComputeConfig={ReplicationSubnetGroupId:<group>, MaxCapacityUnits:2}, ReplicationType=full-load and TableMappings.
4. Call DeleteEndpoint(EndpointArn=<source>) while that config exists.
5. Observe the ClientError: Code is InvalidResourceStateFault as AWS returns, but Message is "endpoint <arn> is used by replication config <config-arn>, and all replication configs associated with the endpoint must be deleted before you can delete the endpoint" instead of AWS's "Endpoint '<arn>' is part of one or more ReplicationConfigs."
6. Replay check dms.endpoint-delete-refused-while-a-replication-config-uses-it to confirm.
