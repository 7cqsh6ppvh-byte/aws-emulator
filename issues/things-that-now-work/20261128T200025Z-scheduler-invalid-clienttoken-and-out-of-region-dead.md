Issue-Source: trace-sweep-divergence
Issue-Trace: scheduler-schedule-group-absent-client-token-refused
Issue-Step: task#1
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: scheduler-schedule-group-absent-client-token-refused scheduler-create-schedule-dead-letter-arn-length-bounds
Issue-Shape-Id: com.amazonaws.scheduler#AWSChronosService
Issue-Key: scheduler|CreateScheduleGroup|4xx->2xx|$.Message
Issue-Key: scheduler|CreateScheduleGroup|4xx->2xx|$headers.x-amzn-errortype
Issue-Key: scheduler|CreateScheduleGroup|4xx->2xx|status
Issue-Key: scheduler|DeleteScheduleGroup|4xx->2xx|$
Issue-Key: scheduler|DeleteScheduleGroup|4xx->2xx|$headers.x-amzn-errortype
Issue-Key: scheduler|DeleteScheduleGroup|4xx->2xx|status
Issue-Key: scheduler|CreateSchedule|4xx->2xx|$.Message
Issue-Key: scheduler|CreateSchedule|4xx->2xx|$headers.x-amzn-errortype
Issue-Key: scheduler|CreateSchedule|4xx->2xx|status
Issue-Key: scheduler|GetSchedule|4xx->2xx|$.Message
Issue-Key: scheduler|GetSchedule|4xx->2xx|$headers.x-amzn-errortype
Issue-Key: scheduler|GetSchedule|4xx->2xx|status
Issue-Key: scheduler|GetScheduleGroup|4xx->2xx|$.Message
Issue-Key: scheduler|GetScheduleGroup|4xx->2xx|$headers.x-amzn-errortype
Issue-Key: scheduler|GetScheduleGroup|4xx->2xx|status
Issue-Key: scheduler|CreateScheduleGroup|2xx->4xx|$.ScheduleGroupArn
Issue-Key: scheduler|CreateScheduleGroup|2xx->4xx|status
Issue-Key: scheduler|GetScheduleGroup|2xx->4xx|$.Arn
Issue-Key: scheduler|GetScheduleGroup|2xx->4xx|$.CreationDate
Issue-Key: scheduler|GetScheduleGroup|2xx->4xx|$.LastModificationDate
Issue-Key: scheduler|GetScheduleGroup|2xx->4xx|$.Name
Issue-Key: scheduler|GetScheduleGroup|2xx->4xx|$.State
Issue-Key: scheduler|GetScheduleGroup|2xx->4xx|status
Issue-Key: scheduler|DeleteScheduleGroup|2xx->4xx|status
Issue-Commit: c39564a61300ac32937290e90956d4802b73853f

# scheduler: invalid ClientToken and out-of-region dead-letter ARNs are accepted with 200 instead of refused, and the wrongly-mutated state desyncs every later step

> _Note: this issue was identified against the code base at commit `c39564a61300ac32937290e90956d4802b73853f`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateScheduleGroup

## Description
Three EventBridge Scheduler request validations are missing: the emulator admits a request AWS refuses, answers 200, and — because it then performs the mutation — leaves the resource in a state that makes every subsequent step of the same fixture diverge too. Three net-new causes, each with its own downstream steps named under its Traces.

Cause 1 of 3: CreateScheduleGroup accepts an empty ClientToken.
AWS: ClientToken is modelled @idempotencyToken with @length min 1 max 64 and @pattern ^[a-zA-Z0-9-_]+$ (Smithy: CreateScheduleGroupInput$ClientToken -> scheduler#ClientToken), and the operation's only modelled 400 client error is ValidationException (Smithy: CreateScheduleGroup errors ConflictException 409, InternalServerException 500, ServiceQuotaExceededException 402, ThrottlingException 429, ValidationException 400). For an explicitly empty ClientToken on this operation the recording shows AWS answering HTTP 400 with an x-amzn-errortype header (shape-checked only by the fixture) and the body member Message holding the single fixed sentence "ClientToken cannot be empty." — that message is entirely fixed text, with no part taken from the request or from state. No schedule group is created.
Emulator: answers HTTP 200 with no Message and no x-amzn-errortype header, and creates the schedule group.
Why: a client that submits an empty idempotency token believes it has an accepted, token-protected create. Against AWS the call fails and nothing exists; against the emulator a group exists under no idempotency token at all, so retry logic and any error handling keyed on ValidationException/"ClientToken cannot be empty." never runs, and the client's view of which groups exist diverges from the service's.
Fix: CreateScheduleGroup's input validation in the scheduler crate — the ClientToken member must be validated (and the request refused) before the group is inserted into state.
Traces: scheduler-schedule-group-absent-client-token-refused#task#1 (the refusal itself). Downstream, caused by the group existing when it must not: #task#2, where GetScheduleGroup must answer 404 ResourceNotFoundException with Message "Schedule group <Name> does not exist." (fixed text around the group name taken from the request) and the emulator answers 200 with the group; and #task#3, where a second CreateScheduleGroup for that name must succeed with 200 and ScheduleGroupArn arn:aws:scheduler:<region>:<account>:schedule-group/<Name> and the emulator answers 409 ConflictException because its own earlier erroneous create already took the name.

Cause 2 of 3: DeleteScheduleGroup accepts an empty clientToken and performs the delete.
AWS: DeleteScheduleGroupInput$ClientToken is bound to the query string as clientToken, @idempotencyToken, @length min 1 max 64, @pattern ^[a-zA-Z0-9-_]+$ (Smithy: scheduler#ClientToken); ValidationException (400) is the operation's modelled client-validation error. The recording shows HTTP 400 with x-amzn-errortype set and a body of exactly {"Message": "ClientToken cannot be empty."} — the same fixed sentence as Cause 1, no variable parts — and the schedule group is left in place.
Emulator: answers HTTP 200 with an empty body, no Message and no errortype header, and deletes the group.
Why: the refusal is the only thing protecting a resource from a malformed delete. A client that sends an empty token sees success and the group gone, where AWS would have kept it; subsequent reads of that group then fail against the emulator and succeed against AWS, which is the opposite of the real failure mode.
Fix: DeleteScheduleGroup's input validation in the scheduler crate — validate the clientToken query parameter before removing the group from state.
Traces: scheduler-schedule-group-absent-client-token-refused#task#4 (the refusal itself). Downstream, caused by the group having been deleted when it must not be: #task#5, where GetScheduleGroup must answer 200 with Arn, Name, State=ACTIVE, CreationDate and LastModificationDate and the emulator answers 404 (the fixture's ACTIVE poll therefore also exhausts its attempts); and #teardown#6, where DeleteScheduleGroup must answer 200 and the emulator answers 404.

Cause 3 of 3: CreateSchedule accepts a DeadLetterConfig.Arn whose region is not the request's region.
AWS: DeadLetterConfig$Arn is an SQS queue ARN, @pattern ^arn:aws[a-z-]*:sqs:[a-z0-9\\-]+:\\d{12}:[a-zA-Z0-9\\-_]+$ with @length min 1 max 1600 (Smithy: scheduler#DeadLetterConfig, scheduler#ResourceArn), and the dead-letter queue must live in the same region the schedule is created in. A syntactically valid ARN naming another region is refused with HTTP 400 and an x-amzn-errortype header, body Message "Access to the resource '<the dead-letter ARN exactly as submitted>' is denied. You must specify a dead-letter resource in the current region '<the region the request was made in>'." The fixed text is "Access to the resource '", "' is denied. You must specify a dead-letter resource in the current region '" and the closing "'."; the two variable slots are the submitted ARN and the service's current region. No schedule is created.
Emulator: answers HTTP 200 with no Message and no x-amzn-errortype header, and creates the schedule with the foreign-region dead-letter queue.
Why: dead-letter delivery across regions is not possible, so a client that mis-targets its DLQ gets a schedule that will silently drop failed invocations instead of the create-time refusal that tells it to fix the ARN.
Fix: CreateSchedule's target validation in the scheduler crate — the DeadLetterConfig.Arn region must be checked against the request's region (alongside the existing pattern/length checks) and the request refused before the schedule is stored.
Traces: scheduler-create-schedule-dead-letter-arn-length-bounds#task#11 (the refusal itself). Downstream, caused by the schedule existing when it must not: #task#12, where GetSchedule must answer 404 ResourceNotFoundException with Message "Schedule <Name> does not exist." (fixed text around the schedule name from the request) and the emulator answers 200 with the schedule.

## Evidence
Cause 1 — fixture scheduler-schedule-group-absent-client-token-refused, step task#1, CreateScheduleGroup:
  expected: status 400, $.Message = "ClientToken cannot be empty.", $headers.x-amzn-errortype present
  actual:   status 200, $.Message missing, $headers.x-amzn-errortype missing
  downstream task#2 GetScheduleGroup: expected 404 + $.Message 'Schedule group <name> does not exist.'; actual 200.
  downstream task#3 CreateScheduleGroup: expected 200 + $.ScheduleGroupArn 'arn:aws:scheduler:<region>:<account>:schedule-group/<name>'; actual 409 with no ScheduleGroupArn.

Cause 2 — same fixture, step task#4, DeleteScheduleGroup:
  expected: status 400, body {"Message": "ClientToken cannot be empty."}, x-amzn-errortype present
  actual:   status 200, empty body {}, no errortype header; the group was deleted.
  downstream task#5 GetScheduleGroup: expected 200 with $.Arn, $.Name, $.State='ACTIVE', $.CreationDate, $.LastModificationDate; actual 404 with all members missing, and the State='ACTIVE' poll gave up after 20 attempts.
  downstream teardown#6 DeleteScheduleGroup: expected 200; actual 404.

Cause 3 — fixture scheduler-create-schedule-dead-letter-arn-length-bounds, step task#11, CreateSchedule:
  expected: status 400, $.Message = "Access to the resource '<arn:aws:sqs:<other-region>:<account>:<queue>>' is denied. You must specify a dead-letter resource in the current region '<request region>'.", x-amzn-errortype present
  actual:   status 200, $.Message missing, no errortype header; the schedule was created.
  downstream task#12 GetSchedule: expected 404 + $.Message 'Schedule <name> does not exist.'; actual 200.
The recorded ARN names an SQS queue in a region other than the one the schedule is created in; only the region mismatch, not the ARN syntax, is what AWS refuses on.

## Steps to Reproduce
1. Boot the emulator and point a scheduler client at it with client-side parameter validation disabled, so the service (not the SDK) does the refusing.
2. Cause 1: CreateScheduleGroup(Name=<new group>, ClientToken=""). Expect 400 ValidationException with Message "ClientToken cannot be empty."; the emulator answers 200. Then GetScheduleGroup(Name=<that group>) — expect 404 "Schedule group <name> does not exist."; the emulator answers 200. Then CreateScheduleGroup(Name=<that group>, ClientToken=<valid token>) — expect 200 with ScheduleGroupArn; the emulator answers 409.
3. Cause 2: with that group existing, DeleteScheduleGroup(Name=<group>, ClientToken=""). Expect 400 with body {"Message": "ClientToken cannot be empty."} and the group still present; the emulator answers 200 and deletes it. Then GetScheduleGroup(Name=<group>) — expect 200/State=ACTIVE; the emulator answers 404. Then DeleteScheduleGroup(Name=<group>, ClientToken=<valid token>) — expect 200; the emulator answers 404.
4. Cause 3: CreateSchedule(Name=<new schedule>, ScheduleExpression=<valid>, FlexibleTimeWindow={Mode:OFF}, Target={Arn:<valid target>, RoleArn:<valid role>, DeadLetterConfig:{Arn:"arn:aws:sqs:<a region other than the client's>:<12-digit account>:<queue name>"}}). Expect 400 with the "Access to the resource '...' is denied. You must specify a dead-letter resource in the current region '...'." message; the emulator answers 200. Then GetSchedule(Name=<that schedule>) — expect 404 "Schedule <name> does not exist."; the emulator answers 200.
