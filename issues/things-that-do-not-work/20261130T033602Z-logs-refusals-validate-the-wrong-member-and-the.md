Issue-Source: trace-sweep-divergence
Issue-Trace: logs-scheduled-query-s3-destination-role-arn-length-bound
Issue-Step: task#5
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: logs-scheduled-query-s3-destination-role-arn-length-bound describe-import-task-batches-status-filter-values
Issue-Shape-Id: com.amazonaws.cloudwatchlogs#Logs_20140328
Issue-Key: logs|CreateScheduledQuery|4xx->4xx|$.message
Issue-Related: 20261128T021229Z-logs-pre-flight-refusals-are-answered-as-resourcenotfoundexception.md
Issue-Related: 20261130T033602Z-logs-validation-refusals-name-the-collection-element-instead.md
Issue-Commit: 39097bd98d70c068eb67be50eb957cfd497e3809

# logs refusals validate the wrong member and the wrong gate on CreateScheduledQuery and DescribeImportTaskBatches

> _Note: this issue was identified against the code base at commit `39097bd98d70c068eb67be50eb957cfd497e3809`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateScheduledQuery

## Description
TWO net-new causes (Cause 1 of 2, Cause 2 of 2). Both are refusals where the emulator answers 400 but checks a DIFFERENT thing than CloudWatch Logs does: in one it validates a different request member and omits a declared pattern constraint, in the other it runs the resource lookup instead of the operation's filter-value gate and so returns a different error code. Unlike the message-rendering family, each of these is a missing/misplaced VALIDATION, so fixing the message text alone will not close them.

=== Cause 1 of 2: CreateScheduledQuery validates destinationConfiguration.s3Configuration.roleArn and never applies the IAM-role-ARN pattern (fixture logs-scheduled-query-s3-destination-role-arn-length-bound, step task#5) ===
AWS: Smithy (on-disk model): CreateScheduledQuery.destinationConfiguration targets DestinationConfiguration {s3Configuration: S3Configuration, lookupTableConfiguration}, and S3Configuration.roleArn targets RoleArn (@required, @length min 1, NO @pattern); modeled error ValidationException (errorKind client, httpError 400). The checked-in model carries no `destinationAuthConfigurations` member and no ARN pattern on RoleArn, so AWS's actual gate here is recorded behavior only: for a scheduled-query create whose S3 destination role ARN is below the length floor, AWS answers HTTP 400 with message "2 validation errors detected: Value at 'destinationAuthConfigurations.1.member.roleArn' failed to satisfy constraint: Member must satisfy regular expression pattern: arn:(?:aws|aws-cn|aws-us-gov|aws-iso-{0,1}[a-z]{0,1}):iam::([0-9]{12}):role\\/(.+); Value at 'destinationAuthConfigurations.1.member.roleArn' failed to satisfy constraint: Member must have length greater than or equal to 1". Two requirements follow. (a) The destination role is bound to an element member of a `destinationAuthConfigurations` list, and the refusal path is 'destinationAuthConfigurations.<index>.member.roleArn' — note AWS DOES use an index-qualified path here, because the failing field is a member of a structure nested in a list. (b) The role value must satisfy the IAM-role-ARN pattern arn:(?:aws|aws-cn|aws-us-gov|aws-iso-{0,1}[a-z]{0,1}):iam::([0-9]{12}):role\\/(.+) IN ADDITION TO the length floor of 1, and both failures are reported in ONE refusal, prefixed with the count ("2 validation errors detected: "). Fixed text: "<n> validation errors detected: ", "Value at '", "' failed to satisfy constraint: Member must satisfy regular expression pattern: ", "' failed to satisfy constraint: Member must have length greater than or equal to ", and the "; " joiner. Variable parts: the error count, the member path (with the element index taken from the request), the pattern and the bound from the model.
Emulator: HTTP 400 with only "1 validation error detected: Value at 'destinationConfiguration.s3Configuration.roleArn' failed to satisfy constraint: Member must have length greater than or equal to 1" — a different member path, a count of 1 instead of 2, and no pattern clause at all. Since the replayed value fails BOTH of AWS's constraints and the emulator reports only the length one, the IAM-role-ARN pattern is not enforced anywhere in this operation's validation (inference from the replay, not a separate recording): a non-empty role string that is not an IAM role ARN — e.g. "my-role" or an ARN of another service — therefore passes the emulator where AWS refuses it.
Why: a client gets a scheduled query CREATED with a destination role that AWS would have rejected, so the divergence is not cosmetic — it is accepted bad state that later delivery attempts cannot honour; and a client that maps the refusal back to its request field is pointed at 'destinationConfiguration.s3Configuration.roleArn', a path AWS never emits, while losing the pattern diagnostic that tells it what a valid role looks like.
Fix: CreateScheduledQuery's input validation (the component that validates the scheduled-query destination/auth configuration) — add the IAM-role-ARN pattern check alongside the length floor, report both violations in one refusal with the correct count, and emit AWS's member path for the destination role.
Traces: logs-scheduled-query-s3-destination-role-arn-length-bound#task#5.

=== Cause 2 of 2: DescribeImportTaskBatches resolves the import before applying its BatchStatus gate, answering ResourceNotFoundException where AWS answers InvalidParameterException (fixture describe-import-task-batches-status-filter-values, step task#2) ===
AWS: Smithy: DescribeImportTaskBatches.importId is @required (@length 1..256, @pattern ^[\-a-zA-Z0-9]+$) and batchImportStatus targets ImportStatusList (member enum ImportStatus: IN_PROGRESS, CANCELLED, COMPLETED, FAILED); the operation models BOTH InvalidParameterException and ResourceNotFoundException (each errorKind client, httpError 400). The model does not state which runs first nor this message, so the gate is recorded behavior only: AWS answers HTTP 400, __type InvalidParameterException, message "BatchStatus must be one of: IN_PROGRESS, COMPLETED, FAILED". Two requirements. (a) There is an operation-level BatchStatus membership gate that is NARROWER than the modeled ImportStatus enum — it accepts only IN_PROGRESS, COMPLETED and FAILED, so a value that passes the Smithy enum check (CANCELLED) is still refused here; this is distinct from the Smithy-level refusal in the same fixture, whose message lists all four modeled values. (b) That gate runs BEFORE the importId is resolved, so it wins over the not-found path. Fixed text of the message: "BatchStatus must be one of: " followed by the accepted list, which is fixed for this operation (IN_PROGRESS, COMPLETED, FAILED) and contains no value taken from the request.
Emulator: HTTP 400 but __type ResourceNotFoundException with message "No matching import found." — the import lookup runs first and the BatchStatus membership gate does not exist, so the caller is told the import is missing rather than that its filter value is unsupported.
Why: the error CODE differs, which is what clients branch on. A caller catching InvalidParameterException to correct its filter instead sees ResourceNotFoundException and takes the resource-recovery path (re-create or re-import), looping forever on a request that is actually malformed; an SDK waiter or retry policy keyed on not-found semantics behaves differently again. The unsupported filter value is never reported at all.
Fix: the DescribeImportTaskBatches handler and its validation — add the BatchStatus membership gate (accepted set IN_PROGRESS, COMPLETED, FAILED) and order it ahead of the importId resolution in the handler's pre-flight.
Traces: describe-import-task-batches-status-filter-values#task#2.

Related but NOT covering: open issue 20261128T021229Z-logs-pre-flight-refusals-are-answered-as-resourcenotfoundexception.md describes the same mis-ordering shape for other logs operations, and 20261127T155721Z-logs-10-net-new-causes-where-a-documented.md covers other unenforced constraints; the replay reports both clusters above as owned by no issue, so neither of these carries their replay keys.

## Evidence
Replayed expected (AWS recording) vs actual (emulator).

1) logs-scheduled-query-s3-destination-role-arn-length-bound#task#5 — CreateScheduledQuery, expected 400 / actual 400, message diverges:
   expected: "2 validation errors detected: Value at 'destinationAuthConfigurations.1.member.roleArn' failed to satisfy constraint: Member must satisfy regular expression pattern: arn:(?:aws|aws-cn|aws-us-gov|aws-iso-{0,1}[a-z]{0,1}):iam::([0-9]{12}):role\\/(.+); Value at 'destinationAuthConfigurations.1.member.roleArn' failed to satisfy constraint: Member must have length greater than or equal to 1"
   actual:   "1 validation error detected: Value at 'destinationConfiguration.s3Configuration.roleArn' failed to satisfy constraint: Member must have length greater than or equal to 1"
   Divergences: error count 2 -> 1; member path 'destinationAuthConfigurations.1.member.roleArn' -> 'destinationConfiguration.s3Configuration.roleArn'; the IAM-role-ARN pattern clause is absent entirely, i.e. the pattern is not enforced.

2) describe-import-task-batches-status-filter-values#task#2 — DescribeImportTaskBatches, expected 400 / actual 400, code AND message diverge:
   expected __type: "InvalidParameterException"   actual __type: "ResourceNotFoundException"
   expected message: "BatchStatus must be one of: IN_PROGRESS, COMPLETED, FAILED"
   actual message:   "No matching import found."
   The fixed text of AWS's message is "BatchStatus must be one of: " plus the operation's accepted list (IN_PROGRESS, COMPLETED, FAILED); nothing in it comes from the request. Note the same fixture's step task#3 shows the Smithy-level enum refusal listing all four modeled values, confirming the three-value gate is a separate, operation-level check.

## Steps to Reproduce
Cause 1 (CreateScheduledQuery): call logs.CreateScheduledQuery with name/queryLanguage/queryString/scheduleExpression/executionRoleArn set and an S3 destination whose role ARN is below the length floor (empty string). AWS answers 400 with TWO validation errors on 'destinationAuthConfigurations.1.member.roleArn' — the IAM-role-ARN pattern and the length floor. The emulator answers 400 with ONE error on 'destinationConfiguration.s3Configuration.roleArn' (length only). Then repeat with a non-empty non-ARN role such as "my-role": AWS refuses on the pattern, the emulator has no pattern check to refuse with. Fixture logs-scheduled-query-s3-destination-role-arn-length-bound, step task#5.

Cause 2 (DescribeImportTaskBatches): call logs.DescribeImportTaskBatches with an importId that does not exist and batchImportStatus=["CANCELLED"] (a value in the modeled ImportStatus enum but outside this operation's accepted BatchStatus set). AWS answers 400 InvalidParameterException "BatchStatus must be one of: IN_PROGRESS, COMPLETED, FAILED"; the emulator answers 400 ResourceNotFoundException "No matching import found.". Repeat with an importId that DOES exist to confirm the gate is missing rather than merely mis-ordered. Fixture describe-import-task-batches-status-filter-values, step task#2.

Replay both fixture#step bindings with replay_wire_corpus and confirm each passes.
