Issue-Source: trace-sweep-divergence
Issue-Trace: glue-materialized-view-refresh-and-entity-lookup-without-existing-resources
Issue-Step: task#4
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: glue-materialized-view-refresh-and-entity-lookup-without-existing-resources
Issue-Shape-Id: com.amazonaws.glue#AWSGlue
Issue-Key: glue|GetEntityRecords|4xx->4xx|$.Message
Issue-Key: glue|GetEntityRecords|4xx->4xx|$.__type
Issue-Commit: 8a4750ca1e4b1f3877ff3001c6bb182f8d05e776

# Glue GetEntityRecords rejects a malformed EntityName as ValidationException with no Message

> _Note: this issue was identified against the code base at commit `8a4750ca1e4b1f3877ff3001c6bb182f8d05e776`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetEntityRecords

## Description
One net-new refusal-path cause in the glue emulator.

Cause 1 of 1: GetEntityRecords called with an EntityName that is not a qualified "DatabaseName"."TableName" pair answers the wrong exception class and carries no message at all.

AWS: Smithy GetEntityRecords models EntityName (target EntityName) as a required input member and lists InvalidInputException among its errors (client error, HTTP 400, alongside EntityNotFoundException, ValidationException, FederationSourceException, AccessDeniedException, GlueEncryptionException, OperationTimeoutException). The recording shows that when the supplied entity name is not in the catalog's two-part qualified form, AWS refuses the call with HTTP 400, __type 'InvalidInputException' and Message 'Invalid entityName, please provide "DatabaseName"."TableName" as entityName.'. That message is wholly fixed text for this error class — it names the required form rather than echoing the caller's value, so there is no variable part to template.

Emulator: HTTP 400 (the status is right) but __type 'ValidationException' and no Message member in the body at all.

Why: a client branches on the error code to decide what to do next — InvalidInputException means "the entity name I built is malformed, re-qualify it", whereas ValidationException is the generic Smithy input-constraint refusal a client treats as a protocol/SDK-level bug it cannot act on. Because the modelled member carries no pattern expressing the two-part form, a caller that sees ValidationException has no way to learn what was wrong, and the Message that would have told it (the one AWS returns) is missing, so nothing is surfaced in logs or to a user.

Fix: the GetEntityRecords handler's input validation / error mapping — parse EntityName into its database and table halves inside the handler and raise InvalidInputException with the service's message, instead of letting the generic Smithy constraint validator answer ValidationException with an empty body.

Traces: glue-materialized-view-refresh-and-entity-lookup-without-existing-resources#task#4 (representative); the same cluster also covers task#5 of that fixture.

Related: the open issue 20261205T041518Z-glue-error-paths-wrong-exception-class-wrong-message.md records the same ValidationException-instead-of-the-modeled-error shape for the business-glossary operations, PutDataCatalogExportConfiguration, GetTables, DescribeConnectionType and CreateJob, but it does not carry this fixture/step or the GetEntityRecords operation, so this cause is net-new and is not closed by fixing that issue.

## Evidence
Replay of trace set simparity-wire-aws-v1 (232 fixtures, 1709 steps, 92.6% passing).

GetEntityRecords, fixture glue-materialized-view-refresh-and-entity-lookup-without-existing-resources, step task#4 (cluster also contains task#5 of the same fixture):
  expected: HTTP 400, $.__type = 'InvalidInputException', $.Message = 'Invalid entityName, please provide "DatabaseName"."TableName" as entityName.'
  actual:   HTTP 400, $.__type = 'ValidationException', $.Message missing

Replay detail verbatim: "$.__type: value_mismatch (expected 'InvalidInputException', got 'ValidationException')\n$.Message: missing (expected 'Invalid entityName, please provide \"DatabaseName\".\"TableName\" as entityName.', got None)". Divergence key: service=glue|GetEntityRecords|status=400->400|keys=$.Message,$.__type.

Model grounding: smithy_query(operation=GetEntityRecords) on com-amazonaws-glue-awsglue.json — input member EntityName {target: EntityName, required: true} (no pattern constraint expressing the qualified form); errors include InvalidInputException (client, httpError 400).

## Steps to Reproduce
1. git clone the repo and boot the emulator built from that checkout.
2. Replay the simparity-wire-aws-v1 wire corpus against it.
3. Replay fixture glue-materialized-view-refresh-and-entity-lookup-without-existing-resources, step task#4 (and task#5): call GetEntityRecords with an EntityName that is not a two-part "DatabaseName"."TableName" value, plus the required Limit.
4. Compare the 400 body's $.__type and $.Message against the recording: it must be __type 'InvalidInputException' with Message 'Invalid entityName, please provide "DatabaseName"."TableName" as entityName.', not __type 'ValidationException' with no Message.
