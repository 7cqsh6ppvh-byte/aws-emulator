Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: scheduler.create-schedule-client-token-outside-length-bounds-rejected
Issue-Shape-Id: com.amazonaws.scheduler#AWSChronosService
Issue-Key: scheduler.create-schedule-client-token-outside-length-bounds-rejected|run#18|AssertionError|assert got == want, f"an empty ClientToken was answered {got!r}, expected {want!r}"
Issue-Commit: 32a84f6563fb23d935f65003e0d1e6c575124928

# scheduler: CreateSchedule's accumulated ValidationException clauses for an empty ClientToken are emitted length-before-pattern instead of AWS's pattern-before-length order

> _Note: this issue was identified against the code base at commit `32a84f6563fb23d935f65003e0d1e6c575124928`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateSchedule

## Description
1 net-new cause.

Cause 1 of 1: when CreateSchedule's ClientToken is submitted as the empty string, the member violates BOTH of its modelled constraints at once, and the emulator accumulates the two clauses into the ValidationException Message in the wrong ORDER.

AWS: Smithy CreateSchedule$ClientToken targets com.amazonaws.scheduler#ClientToken with @length min 1 max 64 and @pattern ^[a-zA-Z0-9-_]+$, and is an @idempotencyToken; CreateSchedule models ValidationException (httpError 400). An empty token trips both constraints, and the recorded AWS answer is 400 ValidationException whose Message puts the PATTERN clause first and the length-minimum clause second: "2 validation errors detected: Value '' at 'clientToken' failed to satisfy constraint: Member must satisfy regular expression pattern: [a-zA-Z0-9-_]+; Value '' at 'clientToken' failed to satisfy constraint: Member must have length greater than or equal to 1". Fixed text of that template: the "<N> validation errors detected: " prefix, the "; " join, the per-clause form "Value '<submitted value>' at '<member path>' failed to satisfy constraint: <constraint sentence>", both constraint sentences ("Member must satisfy regular expression pattern: <pattern printed without its ^...$ anchors>" and "Member must have length greater than or equal to <min>"), and the clause ORDER. Variable: only the rejected value in the Value slot (which comes from the request), the member path, and the min/pattern, which come from the member's own constraints. Status (400) and error code (ValidationException) are correct on both sides; only the Message text diverges, and the Message is a requirement.

Emulator: emits the same two clauses, with the same count prefix and the same wording, but in the opposite order — length-minimum first, pattern second: "2 validation errors detected: Value '' at 'clientToken' failed to satisfy constraint: Member must have length greater than or equal to 1; Value '' at 'clientToken' failed to satisfy constraint: Member must satisfy regular expression pattern: [a-zA-Z0-9-_]+". The same check's other two legs pass: a 64-character token creates the schedule, a 65-character token is refused with the correct single length-maximum clause, and neither refused name reads back from GetSchedule.

Why: a client, SDK conformance test or operator that asserts on the whole Error.Message — or that parses the FIRST clause as the primary violation — is handed a different string from AWS on every CreateSchedule rejection of a member carrying both a pattern and a length bound. Error-text assertions, log comparisons and any retry/branching logic keyed on the leading clause diverge even though the refusal itself was detected correctly.

Fix: the clause-ordering rule in the scheduler crate's accumulated-violation message renderer (the component that joins per-member constraint violations into the ValidationException Message), not CreateSchedule's handler logic — the refusal decision is already right. IMPORTANT for the fixer: open issue 20261202T154916Z-scheduler-accumulated-validationexception-clauses-are-emitted-pattern-before (a WIRE finding on DeleteSchedule$GroupName and CreateScheduleGroup$ClientToken) does NOT cover this check — it carries no replay key for it — and it asserts the OPPOSITE ordering (length-before-pattern) for the very same ClientToken shape on CreateScheduleGroup. The emulator currently emits length-before-pattern, i.e. what that issue asks for, and this behavioral recording of CreateSchedule shows pattern-before-length. A single blanket ordering rule in the shared renderer therefore cannot satisfy both recordings: the ordering must be reconciled against the recordings per operation/member rather than flipped globally, or one of the two will regress. Also related but not covering: 20261128T200025Z-scheduler-invalid-clienttoken-and-out-of-region-dead (ClientToken wrongly ACCEPTED, a different defect) and the resolved 20261128T200025Z-scheduler-validationexception-messages-drop-a-violated-constraint-and (a DROPPED clause and enum value-set order, not clause order).

Traces: behavioral check scheduler.create-schedule-client-token-outside-length-bounds-rejected.

## Evidence
Replay of suite simparity-behavioral-aws-v1 against the emulator built from this checkout: 272/307 passed, 34 mismatched, 1 errored. Service heading '### scheduler'.

[mismatch] scheduler.create-schedule-client-token-outside-length-bounds-rejected
AssertionError raised at check_scheduler_create_schedule_client_token_outside_length_bounds_rejected.py line 113:
  "an empty ClientToken was answered ('ValidationException', \"2 validation errors detected: Value '' at 'clientToken' failed to satisfy constraint: Member must have length greater than or equal to 1; Value '' at 'clientToken' failed to satisfy constraint: Member must satisfy regular expression pattern: [a-zA-Z0-9-_]+\"), expected ('ValidationException', \"2 validation errors detected: Value '' at 'clientToken' failed to satisfy constraint: Member must satisfy regular expression pattern: [a-zA-Z0-9-_]+; Value '' at 'clientToken' failed to satisfy constraint: Member must have length greater than or equal to 1\")"

Expected (AWS, pattern clause first):
  code    ValidationException (HTTP 400)
  Message 2 validation errors detected: Value '' at 'clientToken' failed to satisfy constraint: Member must satisfy regular expression pattern: [a-zA-Z0-9-_]+; Value '' at 'clientToken' failed to satisfy constraint: Member must have length greater than or equal to 1

Actual (emulator, length clause first):
  code    ValidationException (HTTP 400)
  Message 2 validation errors detected: Value '' at 'clientToken' failed to satisfy constraint: Member must have length greater than or equal to 1; Value '' at 'clientToken' failed to satisfy constraint: Member must satisfy regular expression pattern: [a-zA-Z0-9-_]+

Fixed vs variable in that message: FIXED — "2 validation errors detected: ", the "; " join, the member path 'clientToken', both constraint sentences, and the pattern-before-length order. VARIABLE — the rejected value inside "Value '...'" (here the empty string, taken from the request) and the min (1) and pattern ([a-zA-Z0-9-_]+) which come from the member's own @length/@pattern constraints. No per-run value (request id, timestamp, generated name) is involved in the divergence.

Smithy consulted: com.amazonaws.scheduler#ClientToken — string, @length {min 1, max 64}, @pattern ^[a-zA-Z0-9-_]+$; CreateScheduleInput$ClientToken is @idempotencyToken; CreateSchedule models ValidationException at httpError 400.

The check's sibling legs agree with AWS and are not part of this finding: the 64-character token is accepted and its ScheduleArn ends ':schedule/default/<name>'; the 65-character token is refused with exactly "1 validation error detected: Value '<token>' at 'clientToken' failed to satisfy constraint: Member must have length less than or equal to 64"; and GetSchedule reports "Schedule <name> does not exist." for both refused names.

## Steps to Reproduce
1. Boot the emulator and build an EventBridge Scheduler client against it with client-side parameter validation DISABLED (botocore Config(parameter_validation=False)), so the empty token reaches the service instead of being rejected locally.
2. Create a prerequisite SQS queue and an IAM role scheduler.amazonaws.com may assume, allowed sqs:SendMessage on that queue; use {"Arn": <queueArn>, "RoleArn": <roleArn>} as Target.
3. Call CreateSchedule with Name=<any valid name>, ClientToken="" (empty string), ScheduleExpression="rate(7 days)", FlexibleTimeWindow={"Mode":"OFF"}, State="DISABLED", Target=<the target above>.
4. The call is refused 400 ValidationException on both sides. Read Error.Message: AWS emits the PATTERN clause first — "2 validation errors detected: Value '' at 'clientToken' failed to satisfy constraint: Member must satisfy regular expression pattern: [a-zA-Z0-9-_]+; Value '' at 'clientToken' failed to satisfy constraint: Member must have length greater than or equal to 1". The emulator emits the same two clauses with the length-minimum clause first.
5. Confirm the neighbouring legs still hold: a 64-character token of [a-zA-Z0-9-_] creates the schedule; a 65-character token yields the single length-maximum clause; GetSchedule on either refused name answers ResourceNotFoundException "Schedule <name> does not exist.".
6. Re-replay behavioral check scheduler.create-schedule-client-token-outside-length-bounds-rejected to confirm the cause is closed, and re-replay wire fixtures scheduler-delete-schedule-group-name-length-bounds (task#8) and scheduler-schedule-group-client-token-length-bounds (task#5) from issue 20261202T154916Z to confirm the ordering change did not invert those.
