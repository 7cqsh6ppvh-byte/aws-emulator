Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: scheduler__sqs.fifo-queue-target-without-sqs-parameters-refused-while-grouped-twin-delivers scheduler__sqs.standard-queue-target-with-message-group-refused-while-plain-twin-delivers
Issue-Key: scheduler__sqs.fifo-queue-target-without-sqs-parameters-refused-while-grouped-twin-delivers|_first_message#35|AssertionError|raise AssertionError(f"no message reached the FIFO queue within {budget_s:.0f}s")
Issue-Key: scheduler__sqs.standard-queue-target-with-message-group-refused-while-plain-twin-delivers|_await#30|AssertionError|raise AssertionError(f"the standard queue received nothing within {budget_s:.0f}s")
Issue-Commit: b6f3f24b3eda44830c96663acc5ca7d44d0ed6b1

# scheduler__sqs: a one-time schedule whose target is an SQS queue is never delivered — neither a FIFO target with SqsParameters.MessageGroupId nor a plain standard-queue target ever receives the schedule's Input

> _Note: this issue was identified against the code base at commit `b6f3f24b3eda44830c96663acc5ca7d44d0ed6b1`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateSchedule

## Description
Cause 1 of 1: EventBridge Scheduler's templated SQS target produces no delivery. Two checks wire the two halves of that target — a FIFO queue with Target.SqsParameters.MessageGroupId, and a standard queue with no SqsParameters — and in both the positive twin's occurrence never sends a message to the queue, while every refusal leg of the same checks passed.
Failing checks: scheduler__sqs.fifo-queue-target-without-sqs-parameters-refused-while-grouped-twin-delivers, scheduler__sqs.standard-queue-target-with-message-group-refused-while-plain-twin-delivers

AWS: Smithy (com.amazonaws.scheduler) models Target with required Arn (TargetArn, @length 1..1600) and required RoleArn (@pattern ^arn:aws[a-z-]*:iam::\d{12}:role\/[\w+=,.@\/-]+$), optional Input (@length min 1) and SqsParameters -> SqsParameters{MessageGroupId @length 1..128, doc "The FIFO message group ID to use as the target"}. Target.SqsParameters is documented as "The templated target type for the Amazon SQS SendMessage API operation", and the FIFO target additionally requires content-based deduplication on the queue. So for a schedule whose ScheduleExpression is at(<instant>) with FlexibleTimeWindow Mode=OFF and State=ENABLED, Scheduler assumes Target.RoleArn and issues exactly one sqs:SendMessage to Target.Arn at that instant, with MessageBody == Target.Input verbatim; when SqsParameters.MessageGroupId is present the message is sent under that MessageGroupId (readable as the MessageGroupId system attribute), and when SqsParameters is absent on a standard queue the delivered message carries NO MessageGroupId attribute. Recorded behavior: both positive twins deliver their JSON Input to their queue, the FIFO one under MessageGroupId "billing" and the standard one with MessageGroupId absent.

Emulator: both checks reach their final delivery assertion and find the queue empty — `AssertionError: no message reached the FIFO queue within 30s` and `AssertionError: the standard queue received nothing within 30s`. Nothing on the way there was refused: CreateScheduleGroup, the positive CreateSchedule (no retry on the role-not-yet-assumable ValidationException was needed), and GetSchedule all succeeded, GetSchedule echoed Target.SqsParameters == {"MessageGroupId": "billing"} for the FIFO twin, ListSchedules in the group returned exactly the positive twin, and the two negative legs answered EXACTLY as AWS does — ValidationException "Parameters not valid due to the following reason: Parameters SqsParameters must be specified." for a FIFO target with no SqsParameters, ValidationException "Parameters MessageGroupId not valid for the target." for a MessageGroupId on a standard target, each followed by ResourceNotFoundException "Schedule <name> does not exist." from GetSchedule (fixed text with the refused schedule's name as its only variable part). So validation, storage and read-back are all correct; only the occurrence's SendMessage is missing.

Observation caveat, stated plainly: each check's delivery budget is adaptive (max(30, min(240, ctx.time_left()-45))) and collapsed to its 30 s floor on this run, while the schedule's own lead time is at(now+150s) — so the firm observation is that nothing was delivered inside the observed window, not that the occurrence fired and dropped the message. Two sibling dispatch defects are already open and point the same way rather than covering these checks: 20261202T202713Z-batch-scheduler-a-schedule-whose-name-duplicates-an.md (a stored, ENABLED schedule that never fires because the occurrence registry is keyed on Name alone) and 20261203T221001Z-iam-sagemaker-scheduler-sts-the-minimum-privilege-sagemaker--r2.md (the templated SageMaker target never issues its call). Neither names an SQS target or carries either of these replay keys. A fixer should re-replay the two check ids and, if the dispatcher is in fact correct, re-run the same wiring with a lead time inside the harness cap to separate a missing SendMessage from a lead-time-bound observation.

Why: the SQS queue is the most common Scheduler target and the one clients use for fan-out of scheduled work. A client gets a 200 from CreateSchedule, a faithful GetSchedule read-back and an ENABLED schedule, and then no message ever appears — no refusal, no dead-letter delivery via Target.DeadLetterConfig and no failed-invocation signal, so scheduled work silently never happens and there is nothing to alert on. For the FIFO half, even when a message does arrive the MessageGroupId contract (present and equal to SqsParameters.MessageGroupId on FIFO, absent on standard) is what orders a client's per-tenant stream, and it is currently unobservable.

Fix: the occurrence-dispatch component of the scheduler crate — the invocation path for the templated SQS target must, at the occurrence instant, assume Target.RoleArn and call sqs:SendMessage on Target.Arn with MessageBody = Target.Input, passing MessageGroupId from Target.SqsParameters when present (and nothing when absent), for both FIFO and standard queues; the CreateSchedule-side validation it sits behind already behaves correctly and should not be changed.

Traces: the two check ids above.

## Evidence
Check: scheduler__sqs.fifo-queue-target-without-sqs-parameters-refused-while-grouped-twin-delivers
Setup: a FIFO queue <name>.fifo with Attributes {FifoQueue: true, ContentBasedDeduplication: true}; an IAM role trusted by scheduler.amazonaws.com with an inline Allow of sqs:SendMessage on the queue ARN; a schedule group; both schedules share GroupName, ScheduleExpression at(<now+150s>), ScheduleExpressionTimezone UTC, FlexibleTimeWindow {Mode: OFF}, ActionAfterCompletion NONE and Input <json payload>.
PASSED legs (emulator == AWS):
  CreateSchedule(grouped, Target={Arn:<fifo queue arn>, RoleArn:<role>, Input:<payload>, SqsParameters:{MessageGroupId:"billing"}}) -> 200
  CreateSchedule(ungrouped, same Target minus SqsParameters) -> 400 ValidationException "Parameters not valid due to the following reason: Parameters SqsParameters must be specified." (all fixed text)
  GetSchedule(ungrouped) -> ResourceNotFoundException "Schedule <ungrouped> does not exist." (fixed text; <ungrouped> is the requested name)
  ListSchedules(GroupName=<group>) -> exactly {grouped}
  GetSchedule(grouped).Target.SqsParameters -> {"MessageGroupId": "billing"}
FAILING leg: ReceiveMessage(QueueUrl=<fifo queue>, MaxNumberOfMessages=10, WaitTimeSeconds=10, MessageSystemAttributeNames=["All"]) polled for the whole budget returns no messages.
  Expected: one message with Body == the schedule Input verbatim and Attributes.MessageGroupId == "billing".
  Actual: AssertionError: no message reached the FIFO queue within 30s  (run.py frame: `msg = _first_message(sqs, queue_url, budget)`).

Check: scheduler__sqs.standard-queue-target-with-message-group-refused-while-plain-twin-delivers
Setup: one standard queue; an IAM role trusted by scheduler.amazonaws.com allowed sqs:SendMessage on it; a schedule group; both schedules share at(<now+150s>), UTC, FlexibleTimeWindow {Mode: OFF}, ActionAfterCompletion NONE and Input <json body>.
PASSED legs (emulator == AWS):
  CreateSchedule(plain, Target={Arn:<queue arn>, RoleArn:<role>, Input:<body>}) -> 200
  CreateSchedule(grouped, same Target plus SqsParameters:{MessageGroupId:"tenant-a"}) -> 400 ValidationException "Parameters MessageGroupId not valid for the target." (all fixed text)
  GetSchedule(grouped) -> ResourceNotFoundException "Schedule <grouped> does not exist."
  ListSchedules(GroupName=<group>) -> exactly {plain}
FAILING leg: ReceiveMessage on the standard queue returns nothing for the whole budget.
  Expected: one message with Body == the schedule Input verbatim and NO MessageGroupId attribute.
  Actual: AssertionError: the standard queue received nothing within 30s  (frame: `msg = _await(sqs, url, 240.0 if left is None else max(30.0, min(240.0, left - 45.0)))`).

Queue names, role names, group names, schedule names, the generated JSON payloads, the account id and the fire instant are per-run values and not part of the requirement; the existence of the SendMessage, the Body == Input identity and the MessageGroupId presence rule are.

## Steps to Reproduce
1. Boot the emulator.
2. FIFO half: sqs:CreateQueue(QueueName="<name>.fifo", Attributes={FifoQueue:"true", ContentBasedDeduplication:"true"}); sqs:GetQueueAttributes for QueueArn.
3. iam:CreateRole with AssumeRolePolicyDocument allowing sts:AssumeRole to Principal {Service: scheduler.amazonaws.com}; iam:PutRolePolicy allowing sqs:SendMessage on that queue ARN.
4. scheduler:CreateScheduleGroup(Name=<group>).
5. scheduler:CreateSchedule(Name=<grouped>, GroupName=<group>, ScheduleExpression="at(<now+90s>)", ScheduleExpressionTimezone="UTC", FlexibleTimeWindow={Mode:"OFF"}, ActionAfterCompletion="NONE", Target={Arn:<fifo queue arn>, RoleArn:<role arn>, Input:"{\"order\":\"<id>\"}", SqsParameters:{MessageGroupId:"billing"}}) -> expect 200.
6. Confirm the refusal twin still behaves: CreateSchedule with the same Target minus SqsParameters -> ValidationException "Parameters not valid due to the following reason: Parameters SqsParameters must be specified.", and GetSchedule on that name -> ResourceNotFoundException "Schedule <name> does not exist.".
7. After the fire instant, sqs:ReceiveMessage(QueueUrl=<fifo queue>, MaxNumberOfMessages=10, WaitTimeSeconds=10, MessageSystemAttributeNames=["All"]) repeatedly.
   Expect one message whose Body equals the Input verbatim and whose Attributes.MessageGroupId == "billing". Observe: the queue stays empty.
8. Standard half: sqs:CreateQueue(QueueName=<plain>); repeat steps 3-5 with Target={Arn:<queue arn>, RoleArn:<role arn>, Input:"{\"job\":\"<id>\"}"} and no SqsParameters; confirm the MessageGroupId twin is refused with ValidationException "Parameters MessageGroupId not valid for the target.".
9. After the fire instant, ReceiveMessage on the standard queue. Expect one message whose Body equals the Input and which carries no MessageGroupId attribute. Observe: the queue stays empty.
10. Note while reproducing: use a lead time well inside the per-check harness cap (the recorded checks use at(now+150s) with a 30-240 s adaptive receive budget), so a missing SendMessage is not confused with a lead-time-bound observation.
