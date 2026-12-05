Issue-Source: trace-sweep-divergence
Issue-Trace: describe-import-task-batches-status-filter-values
Issue-Step: task#3
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: describe-import-task-batches-status-filter-values logs-describe-field-indexes-index-category-enum logs-get-scheduled-query-history-execution-status-enum logstagchar-create-log-group-tag-value-charset
Issue-Shape-Id: com.amazonaws.cloudwatchlogs#Logs_20140328
Issue-Key: logs|DescribeImportTaskBatches|4xx->4xx|$.message
Issue-Key: logs|DescribeFieldIndexes|4xx->4xx|$.message
Issue-Key: logs|GetScheduledQueryHistory|4xx->4xx|$.message
Issue-Key: logs|CreateLogGroup|4xx->4xx|$.message
Issue-Commit: 39097bd98d70c068eb67be50eb957cfd497e3809

# logs validation refusals name the collection element instead of the container member and drop AWS's wrapped constraint set

> _Note: this issue was identified against the code base at commit `39097bd98d70c068eb67be50eb957cfd497e3809`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeImportTaskBatches

## Description
FOUR net-new causes (Cause 1 of 4 .. Cause 4 of 4), all one root cause in the logs request-validation error formatter: when a constraint declared on the ELEMENT of a list, or on the VALUE of a map, is violated, CloudWatch Logs reports the failure against the CONTAINER member's name and wraps the element/value constraints in a bracketed group ("Member must satisfy constraint: [ ... ]" for a list, "Map value must satisfy constraint: [ ... ]" for a map), enumerating every constraint declared on the element/value shape. The emulator instead reports the failure against the offending element's own path (`<member>.<index>.member` for a list, `<member>.<key>` for a map) and names only the single constraint that happened to fail. Status (400) and error code are already correct in every cause; only the message text diverges. SCOPING NOTE for the fixer: the aggregate form applies to constraints declared on the element/value SHAPE itself. AWS does still emit per-element paths when the failing thing is a MEMBER OF A STRUCTURE nested inside a list (a separate replayed logs refusal names 'destinationAuthConfigurations.1.member.roleArn'), so the formatter must not be changed to collapse those.

=== Cause 1 of 4: DescribeImportTaskBatches / batchImportStatus (fixture describe-import-task-batches-status-filter-values, step task#3) ===
AWS: Smithy: DescribeImportTaskBatches.batchImportStatus targets ImportStatusList (list; member targets enum ImportStatus with values IN_PROGRESS, CANCELLED, COMPLETED, FAILED); modeled error InvalidParameterException (errorKind client, httpError 400). The model does not state the message text, so the wording is recorded behavior only: the recording answers HTTP 400, __type InvalidParameterException, message "1 validation error detected: Value at 'batchImportStatus' failed to satisfy constraint: Member must satisfy constraint: [Member must satisfy enum value set: [IN_PROGRESS, COMPLETED, CANCELLED, FAILED]]". Fixed text of that message class: "<n> validation error(s) detected: ", "Value at '", "' failed to satisfy constraint: Member must satisfy constraint: [", "Member must satisfy enum value set: [", and the closing brackets. Variable parts, taken from the request and the model: the error count, the CONTAINER member name as the request spells it (batchImportStatus), and the enum value set.
Emulator: same status 400 and same code InvalidParameterException, but message "1 validation error detected: Value at 'batchImportStatus.1.member' failed to satisfy constraint: Member must satisfy enum value set: [IN_PROGRESS, COMPLETED, CANCELLED, FAILED]" — the path is suffixed with the element index and the literal "member", and the element constraint is not wrapped in "Member must satisfy constraint: [ ... ]".
Why: a client that maps a validation refusal back to the request field it submitted reads a member path CloudWatch Logs never emits (an index-qualified path for a field the client sent as a plain list), so field-level error surfacing in a console/form binds the error to no input; any equality or regex assertion on the documented refusal text fails.
Fix: the shared request-validation message formatter for the logs service (the component that renders a constraint violation into the InvalidParameterException/ValidationException `message`), not the DescribeImportTaskBatches handler — all four causes come out of that one renderer.
Traces: describe-import-task-batches-status-filter-values#task#3.

=== Cause 2 of 4: DescribeFieldIndexes / indexCategories (fixture logs-describe-field-indexes-index-category-enum, step task#6) ===
AWS: Smithy: DescribeFieldIndexes.indexCategories targets IndexCategories (list, @length min 0 max 4; member targets enum IndexCategory with values DEFAULT, CUSTOM, AUTO, INACTIVE); modeled error InvalidParameterException (client, httpError 400). Message wording is recorded behavior only: HTTP 400 with message "1 validation error detected: Value at 'indexCategories' failed to satisfy constraint: Member must satisfy constraint: [Member must satisfy enum value set: [DEFAULT, INACTIVE, AUTO, CUSTOM]]" — again the container member name, with the element's enum constraint bracketed.
Emulator: 400 with "1 validation error detected: Value at 'indexCategories.1.member' failed to satisfy constraint: Member must satisfy enum value set: [DEFAULT, INACTIVE, AUTO, CUSTOM]". The accepted value set itself matches; only the member path and the missing "Member must satisfy constraint: [ ... ]" wrapper diverge.
Why: same as Cause 1 — the refusal points at a path the caller's request does not contain.
Fix: same shared validation message formatter.
Traces: logs-describe-field-indexes-index-category-enum#task#6 (cluster also covers #task#7).

=== Cause 3 of 4: GetScheduledQueryHistory / executionStatuses (fixture logs-get-scheduled-query-history-execution-status-enum, step task#5) ===
AWS: Smithy: GetScheduledQueryHistory.executionStatuses targets ExecutionStatusList (list; member targets enum ExecutionStatus with values Running, InvalidQuery, Complete, Failed, Timeout); modeled error ValidationException (client, httpError 400). Message wording recorded behavior only: HTTP 400 with "1 validation error detected: Value at 'executionStatuses' failed to satisfy constraint: Member must satisfy constraint: [Member must satisfy enum value set: [Timeout, InvalidQuery, Complete, Failed, Running]]".
Emulator: 400 with "1 validation error detected: Value at 'executionStatuses.1.member' failed to satisfy constraint: Member must satisfy enum value set: [Timeout, InvalidQuery, Complete, Failed, Running]".
Why: same as Cause 1.
Fix: same shared validation message formatter.
Traces: logs-get-scheduled-query-history-execution-status-enum#task#5 (cluster also covers #task#6).

=== Cause 4 of 4: CreateLogGroup / tags map VALUE constraints (fixture logstagchar-create-log-group-tag-value-charset, step task#1) ===
AWS: Smithy: CreateLogGroup.tags targets Tags (map, @length min 1 max 50) whose value targets TagValue (@length min 0 max 256, @pattern ^([\p{L}\p{Z}\p{N}_.:/=+\-@]*)$); modeled error InvalidParameterException (client, httpError 400). Message wording recorded behavior only: HTTP 400 with "1 validation error detected: Value at 'tags' failed to satisfy constraint: Map value must satisfy constraint: [Member must have length less than or equal to 256, Member must have length greater than or equal to 0, Member must satisfy regular expression pattern: ^([\p{L}\p{Z}\p{N}_.:/=+\-@]*)$]". Two requirements here: the path is the map member itself ('tags'), never the offending key; and the bracketed group lists EVERY constraint declared on TagValue (max length, min length, pattern), not only the one that failed. Fixed text: "Value at '", "' failed to satisfy constraint: Map value must satisfy constraint: [", "Member must have length less than or equal to ", "Member must have length greater than or equal to ", "Member must satisfy regular expression pattern: ". Variable parts: the map member name from the request and the bounds/pattern from the model.
Emulator: 400 with "1 validation error detected: Value at 'tags.team' failed to satisfy constraint: Member must satisfy regular expression pattern: ^([\p{L}\p{Z}\p{N}_.:/=+\-@]*)$" — the offending tag KEY is interpolated into the path, the "Map value must satisfy constraint: [ ... ]" wrapper is absent, and the two @length constraints on TagValue are omitted from the group.
Why: the emulator leaks the request's tag key into the member path (so the message varies with caller data where AWS's does not) and under-reports the constraint set, so a client cannot discover the 0..256 length bound from a refusal the way it can on AWS.
Fix: same shared validation message formatter — specifically its map-value branch.
Traces: logstagchar-create-log-group-tag-value-charset#task#1.

Related but NOT covering: open issue 20261128T021229Z-logs-collection-and-null-constraint-failures-are-rendered.md and open issue 20261127T155721Z-logs-9-net-new-causes-in-validation-error.md describe the same family, but the replay reports these four clusters as owned by no issue, i.e. no open issue carries their replay keys (ListAggregateLogGroupSummaries/accountIdentifiers and ListLogAnomalyDetectors/filterLogGroupArn ARE owned and are deliberately excluded here). The four causes above must be re-replayed on their own fixtures to be closed.

## Evidence
Replayed expected (AWS recording) vs actual (emulator), all four at HTTP 400 with the correct error code; the whole divergence is the `message` string.

1) describe-import-task-batches-status-filter-values#task#3 — DescribeImportTaskBatches
   expected: "1 validation error detected: Value at 'batchImportStatus' failed to satisfy constraint: Member must satisfy constraint: [Member must satisfy enum value set: [IN_PROGRESS, COMPLETED, CANCELLED, FAILED]]"
   actual:   "1 validation error detected: Value at 'batchImportStatus.1.member' failed to satisfy constraint: Member must satisfy enum value set: [IN_PROGRESS, COMPLETED, CANCELLED, FAILED]"

2) logs-describe-field-indexes-index-category-enum#task#6 (and #task#7) — DescribeFieldIndexes
   expected: "1 validation error detected: Value at 'indexCategories' failed to satisfy constraint: Member must satisfy constraint: [Member must satisfy enum value set: [DEFAULT, INACTIVE, AUTO, CUSTOM]]"
   actual:   "1 validation error detected: Value at 'indexCategories.1.member' failed to satisfy constraint: Member must satisfy enum value set: [DEFAULT, INACTIVE, AUTO, CUSTOM]"

3) logs-get-scheduled-query-history-execution-status-enum#task#5 (and #task#6) — GetScheduledQueryHistory
   expected: "1 validation error detected: Value at 'executionStatuses' failed to satisfy constraint: Member must satisfy constraint: [Member must satisfy enum value set: [Timeout, InvalidQuery, Complete, Failed, Running]]"
   actual:   "1 validation error detected: Value at 'executionStatuses.1.member' failed to satisfy constraint: Member must satisfy enum value set: [Timeout, InvalidQuery, Complete, Failed, Running]"

4) logstagchar-create-log-group-tag-value-charset#task#1 — CreateLogGroup
   expected: "1 validation error detected: Value at 'tags' failed to satisfy constraint: Map value must satisfy constraint: [Member must have length less than or equal to 256, Member must have length greater than or equal to 0, Member must satisfy regular expression pattern: ^([\p{L}\p{Z}\p{N}_.:/=+\-@]*)$]"
   actual:   "1 validation error detected: Value at 'tags.team' failed to satisfy constraint: Member must satisfy regular expression pattern: ^([\p{L}\p{Z}\p{N}_.:/=+\-@]*)$"

Common pattern: AWS = container member path + bracketed full constraint set of the element/value shape; emulator = per-element/per-key path + only the failing constraint.

## Steps to Reproduce
Cause 1: call logs.DescribeImportTaskBatches with a valid importId and batchImportStatus containing one value outside the ImportStatus enum; read the 400 InvalidParameterException message. Expect the violation reported at 'batchImportStatus' with "Member must satisfy constraint: [Member must satisfy enum value set: [...]]"; the emulator reports 'batchImportStatus.1.member' with the bare enum-set clause. (Fixture describe-import-task-batches-status-filter-values, step task#3.)

Cause 2: call logs.DescribeFieldIndexes with logGroupIdentifiers set and indexCategories containing one value outside the IndexCategory enum; compare the 400 message. (Fixture logs-describe-field-indexes-index-category-enum, step task#6.)

Cause 3: call logs.GetScheduledQueryHistory with identifier/startTime/endTime set and executionStatuses containing one value outside the ExecutionStatus enum; compare the 400 message. (Fixture logs-get-scheduled-query-history-execution-status-enum, step task#5.)

Cause 4: call logs.CreateLogGroup with a legal logGroupName and tags={"team": "<value containing a character outside ^([\p{L}\p{Z}\p{N}_.:/=+\-@]*)$>"}; compare the 400 message. Expect the violation at 'tags' with "Map value must satisfy constraint: [ <max length>, <min length>, <pattern> ]"; the emulator reports 'tags.team' with the pattern clause only. (Fixture logstagchar-create-log-group-tag-value-charset, step task#1.)

Replay all four with replay_wire_corpus and confirm each listed fixture#step passes.
