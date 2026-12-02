Issue-Source: trace-sweep-divergence
Issue-Trace: scheduler-delete-schedule-group-name-length-bounds
Issue-Step: task#8
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: scheduler-delete-schedule-group-name-length-bounds scheduler-schedule-group-client-token-length-bounds
Issue-Shape-Id: com.amazonaws.scheduler#AWSChronosService
Issue-Key: scheduler|DeleteSchedule|4xx->4xx|$.Message
Issue-Key: scheduler|CreateScheduleGroup|4xx->4xx|$.Message
Issue-Commit: 4f159348e7951d79322bf51de4e7ee0daf2ab61f

# scheduler: accumulated ValidationException clauses are emitted pattern-before-length instead of AWS's length-before-pattern order

> _Note: this issue was identified against the code base at commit `4f159348e7951d79322bf51de4e7ee0daf2ab61f`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DeleteSchedule

## Description
When one input member violates BOTH its @length lower bound and its @pattern, AWS accumulates both violations into a single ValidationException Message and emits them in a fixed order: the LENGTH clause first, then the PATTERN clause. The emulator accumulates both (the count prefix "2 validation errors detected" is right) but emits them in the opposite order, pattern-before-length. Status (400) and error code (ValidationException — the only modelled 400 on both operations, Smithy: DeleteSchedule / CreateScheduleGroup errors ValidationException httpError 400) are correct on both sides; only the Message text diverges, and the Message is a requirement.

The message template AWS uses is: "<N> validation errors detected: " followed by one clause per violation joined by "; ", each clause reading "Value '<submitted value>' at '<member path>' failed to satisfy constraint: <constraint sentence>". FIXED text: the count prefix, the member path, the constraint sentences ("Member must have length greater than or equal to <min>" and "Member must satisfy regular expression pattern: <pattern printed without its ^...$ anchors>"), the "; " join, and the ORDER of the clauses. VARIABLE: only the rejected value in the "Value '...'" slot, which comes from the request, and the min/pattern, which come from the member's own constraints. 2 net-new causes, one root cause.

Cause 1 of 2: DeleteSchedule's GroupName query parameter, when submitted empty.
AWS: Smithy DeleteSchedule$GroupName targets scheduler#ScheduleGroupName with @length min 1 max 64 and @pattern ^[0-9a-zA-Z-_.]+$ (httpQuery "groupName", so the member path printed is 'groupName'). An empty value trips both constraints and AWS answers 400 ValidationException with the length clause first: "2 validation errors detected: Value '' at 'groupName' failed to satisfy constraint: Member must have length greater than or equal to 1; Value '' at 'groupName' failed to satisfy constraint: Member must satisfy regular expression pattern: [0-9a-zA-Z-_.]+".
Emulator: emits the same two clauses with the pattern clause first and the length clause second — "2 validation errors detected: Value '' at 'groupName' failed to satisfy constraint: Member must satisfy regular expression pattern: [0-9a-zA-Z-_.]+; Value '' at 'groupName' failed to satisfy constraint: Member must have length greater than or equal to 1".
Why: the refusal Message is a requirement. A client, SDK test or operator asserting on the whole Message (or parsing the first clause, which is conventionally the primary violation) sees a different string from AWS on every boundary rejection of this member, so error-text assertions and log comparisons diverge even though the condition was detected.
Fix: the clause-ordering of the accumulated violation list in the scheduler crate's validation-message renderer — violations for one member must be ordered length-then-pattern as AWS emits them, independent of the order in which the constraint checks happen to run.
Traces: scheduler-delete-schedule-group-name-length-bounds#task#8 (operation DeleteSchedule, 400 vs 400, $.Message).

Cause 2 of 2: CreateScheduleGroup's ClientToken body member, when submitted empty — same inversion on a different operation and a different member, so the defect is in the shared renderer and not in one handler.
AWS: Smithy CreateScheduleGroup$ClientToken targets scheduler#ClientToken with @length min 1 max 64 and @pattern ^[a-zA-Z0-9-_]+$ and is an @idempotencyToken. An empty value trips both, and AWS answers 400 ValidationException with the length clause first: "2 validation errors detected: Value '' at 'clientToken' failed to satisfy constraint: Member must have length greater than or equal to 1; Value '' at 'clientToken' failed to satisfy constraint: Member must satisfy regular expression pattern: [a-zA-Z0-9-_]+".
Emulator: pattern clause first, length clause second, otherwise identical.
Why: same as Cause 1 — the Message a client is handed for a rejected idempotency token does not match AWS's.
Fix: same renderer; fixing the ordering rule once must cover every member that carries both a length bound and a pattern, on every scheduler operation.
Traces: scheduler-schedule-group-client-token-length-bounds#task#5 (operation CreateScheduleGroup, 400 vs 400, $.Message).

Related open issues (neither covers these steps): "scheduler: ValidationException messages drop a violated constraint and print enum value sets in model order" (20261128T200025Z-scheduler-validationexception-messages-drop-a-violated-constraint-and) owns the same inversion for CreateSchedule's target.deadLetterConfig.arn and is about a DROPPED clause plus enum value-set order, not clause order; and "cloudformation__resource-groups__scheduler__sqs: ..." (20261127T123834Z) mentions accumulated-clause order behaviorally but carries no wire replay key for these fixtures. Fixing them together is expected.

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout (score 89.2%, 48 mismatched steps).

Cause 1 — fixture scheduler-delete-schedule-group-name-length-bounds, step task#8, DeleteSchedule, status 400 expected and 400 actual (only $.Message diverges):
  expected $.Message: "2 validation errors detected: Value '' at 'groupName' failed to satisfy constraint: Member must have length greater than or equal to 1; Value '' at 'groupName' failed to satisfy constraint: Member must satisfy regular expression pattern: [0-9a-zA-Z-_.]+"
  actual   $.Message: "2 validation errors detected: Value '' at 'groupName' failed to satisfy constraint: Member must satisfy regular expression pattern: [0-9a-zA-Z-_.]+; Value '' at 'groupName' failed to satisfy constraint: Member must have length greater than or equal to 1"
  Fixed text: the "2 validation errors detected: " prefix, the member path 'groupName', both constraint sentences, the "; " join and the length-before-pattern order. Variable: only the rejected value in the Value slot (here the empty string) and the member's own min (1) and pattern.

Cause 2 — fixture scheduler-schedule-group-client-token-length-bounds, step task#5, CreateScheduleGroup, status 400 expected and 400 actual (only $.Message diverges):
  expected $.Message: "2 validation errors detected: Value '' at 'clientToken' failed to satisfy constraint: Member must have length greater than or equal to 1; Value '' at 'clientToken' failed to satisfy constraint: Member must satisfy regular expression pattern: [a-zA-Z0-9-_]+"
  actual   $.Message: the same two clauses with the pattern clause first and the length clause second.
  Fixed/variable split as in Cause 1, with the member path 'clientToken' and the pattern [a-zA-Z0-9-_]+.

Both clusters are reported with verdict "mismatch", stub_path empty and owned_by empty, i.e. net-new and not covered by any open issue's replay key.

## Steps to Reproduce
1. Boot the emulator and point an EventBridge Scheduler client at it with client-side parameter validation DISABLED, so the service does the refusing.
2. Cause 1: call DeleteSchedule with a valid Name and an EMPTY GroupName query parameter (DELETE /schedules/<name>?groupName=). The call is refused 400 ValidationException on both sides; read Error.Message. It must read "2 validation errors detected: Value '' at 'groupName' failed to satisfy constraint: Member must have length greater than or equal to 1; Value '' at 'groupName' failed to satisfy constraint: Member must satisfy regular expression pattern: [0-9a-zA-Z-_.]+". The emulator returns the same two clauses with the pattern clause first.
3. Cause 2: call CreateScheduleGroup with a valid Name and ClientToken set to the empty string. Read Error.Message: the length clause must precede the pattern clause for 'clientToken'; the emulator emits pattern first.
4. Re-replay fixtures scheduler-delete-schedule-group-name-length-bounds (step task#8) and scheduler-schedule-group-client-token-length-bounds (step task#5) to confirm both causes are closed.
