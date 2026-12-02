Issue-Source: trace-sweep-divergence
Issue-Trace: scheduler-schedule-eventbridge-source-length-bounds
Issue-Step: task#6
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: scheduler-schedule-eventbridge-source-length-bounds scheduler-update-schedule-flexible-window-mode-enum
Issue-Shape-Id: com.amazonaws.scheduler#AWSChronosService
Issue-Key: scheduler|CreateSchedule|4xx->4xx|$.Message
Issue-Key: scheduler|UpdateSchedule|4xx->4xx|$.Message
Issue-Commit: c39564a61300ac32937290e90956d4802b73853f

# scheduler: ValidationException messages drop a violated constraint and print enum value sets in model order

> _Note: this issue was identified against the code base at commit `c39564a61300ac32937290e90956d4802b73853f`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateSchedule

## Description
Status (400) and error code (ValidationException, the operation's only modelled 400 — Smithy: CreateSchedule/UpdateSchedule errors ValidationException httpError 400) are correct in both cases; only the Message text diverges, and the Message is a requirement. Two net-new causes.

Cause 1 of 2: a member that violates BOTH its length bound and its pattern is reported with only the length violation, so the message announces "1 validation error detected" where AWS announces 2.
AWS: target.eventBridgeParameters.source is @required with @length min 1 max 256 AND @pattern ^(?=[/\\.\\-_A-Za-z0-9]+)((?!aws\\.).*)|(\\$(\\.[\\w_-]+(\\[(\\d+|\\*)\\])*)*)$ (Smithy: scheduler#EventBridgeParameters$Source -> scheduler#Source). An empty string trips both, and AWS accumulates both into one message: "<N> validation errors detected: " followed by one clause per violation joined by "; ", each clause "Value '<submitted value>' at '<member path>' failed to satisfy constraint: <constraint sentence>". For an empty source the length clause carries "Member must have length greater than or equal to 1" and the pattern clause carries "Member must satisfy regular expression pattern: " plus the member's pattern (printed without the ^...$ anchors). The count prefix, the member path and both constraint sentences are fixed text; only the "Value '...'" slot comes from the request.
Emulator: emits only the length clause and therefore the singular prefix — "1 validation error detected: Value '' at 'target.eventBridgeParameters.source' failed to satisfy constraint: Member must have length greater than or equal to 1" — dropping the pattern violation entirely.
Why: a client or operator reading the refusal is told the value is merely too short, when the value also fails the source pattern; fixing only the reported problem still gets refused. Any comparison against AWS's Message (including the error count) diverges.
Fix: the validation pass for CreateSchedule/UpdateSchedule in the scheduler crate — a member must have every constraint evaluated and every violation accumulated, not short-circuit on the first failing bound, and the "N validation error(s) detected" prefix must follow the accumulated count.
Traces: scheduler-schedule-eventbridge-source-length-bounds#task#6.

Cause 2 of 2: an enum-constraint refusal lists the enum's values in Smithy declaration order instead of the order AWS prints.
AWS: the constraint sentence is "Member must satisfy enum value set: [<v>, <v>, ...]" and for flexibleTimeWindow.mode AWS prints [FLEXIBLE, OFF]. Smithy declares scheduler#FlexibleTimeWindowMode values as [OFF, FLEXIBLE] (member FlexibleTimeWindow$Mode, @required), so the emitted order is NOT the model order. The sentence and the value list are fixed text; only the rejected value in the "Value '...'" slot comes from the request.
Emulator: prints the model order — "... failed to satisfy constraint: Member must satisfy enum value set: [OFF, FLEXIBLE]" — for UpdateSchedule as well as CreateSchedule.
Why: the refusal message is a requirement, and a client or test asserting on the whole Message sees a different value set for this member on every enum rejection.
Fix: the enum-constraint arm of the scheduler crate's validation-message renderer needs the per-enum emitted order rather than the model's declaration order.
Traces: scheduler-update-schedule-flexible-window-mode-enum#task#3. NOTE: the open behavioral issue "scheduler: ValidationException message rendering diverges on four axes ..." (20261127T123834Z-scheduler-validationexception-message-rendering-diverges-on-four-axes) describes this same enum-order fault for CreateSchedule under its Cause 3, but it carries no wire replay key for this fixture step, so this step is filed here; fixing them together is expected. That issue's Cause 4 is about the ORDER of two accumulated clauses — Cause 1 above is different: a clause is missing altogether.

## Evidence
Cause 1 — fixture scheduler-schedule-eventbridge-source-length-bounds, step task#6, CreateSchedule, status 400 both sides:
  expected $.Message: "2 validation errors detected: Value '' at 'target.eventBridgeParameters.source' failed to satisfy constraint: Member must have length greater than or equal to 1; Value '' at 'target.eventBridgeParameters.source' failed to satisfy constraint: Member must satisfy regular expression pattern: (?=[/\\.\\-_A-Za-z0-9]+)((?!aws\\.).*)|(\\$(\\.[\\w_-]+(\\[(\\d+|\\*)\\])*)*)"
  actual   $.Message: "1 validation error detected: Value '' at 'target.eventBridgeParameters.source' failed to satisfy constraint: Member must have length greater than or equal to 1"
  (fixed text: the count prefix, the member path 'target.eventBridgeParameters.source', both constraint sentences and the pattern; variable: the rejected value in the Value slot, here the empty string.)

Cause 2 — fixture scheduler-update-schedule-flexible-window-mode-enum, step task#3, UpdateSchedule, status 400 both sides:
  expected $.Message: "1 validation error detected: Value '<rejected mode>' at 'flexibleTimeWindow.mode' failed to satisfy constraint: Member must satisfy enum value set: [FLEXIBLE, OFF]"
  actual   $.Message: the same sentence with the value set printed as "[OFF, FLEXIBLE]"
  The affected cluster shows the same divergence on the following step of that fixture (task#4).

## Steps to Reproduce
1. Boot the emulator and point a scheduler client at it with client-side parameter validation disabled, so the service does the refusing.
2. Cause 1: CreateSchedule with a valid Name/ScheduleExpression/FlexibleTimeWindow and Target.EventBridgeParameters = {"DetailType": "<valid>", "Source": ""}. Read Error.Message: it must begin "2 validation errors detected:" and carry both the length clause and the "Member must satisfy regular expression pattern:" clause for 'target.eventBridgeParameters.source'; the emulator reports only one error.
3. Cause 2: UpdateSchedule on an existing schedule with FlexibleTimeWindow = {"Mode": "SOMETIMES"}. Read Error.Message: the enum value set must print as [FLEXIBLE, OFF]; the emulator prints [OFF, FLEXIBLE].
