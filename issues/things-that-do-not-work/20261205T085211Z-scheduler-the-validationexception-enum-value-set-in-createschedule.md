Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: scheduler.create-schedule-ecs-placement-strategy-type-outside-enum-rejected
Issue-Shape-Id: com.amazonaws.scheduler#AWSChronosService
Issue-Key: scheduler.create-schedule-ecs-placement-strategy-type-outside-enum-rejected|run#27|AssertionError|assert got == ("ValidationException",
Issue-Commit: 75b6afd9934763439d039c4767dc476965e7ea50

# scheduler: the ValidationException enum-value-set in CreateSchedule's message is rendered in Smithy declaration order instead of AWS's sorted order

> _Note: this issue was identified against the code base at commit `75b6afd9934763439d039c4767dc476965e7ea50`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateSchedule

## Description
One net-new root cause in EventBridge Scheduler's field-validation message serializer.

Cause 1 of 1: when a member constrained by an enum is given a value outside the value set, the emulator refuses the call with the right status and the right error code, but renders the trailing value set in the order the Smithy model declares the enum rather than the order AWS emits, so the error message text diverges.

AWS: CreateSchedule refuses a Target.EcsParameters.PlacementStrategy entry whose `type` is outside the enum with 400 ValidationException and the standard single-violation message `1 validation error detected: Value '<value>' at '<member path>' failed to satisfy constraint: Member must satisfy enum value set: [<value set>]`. Fixed text: `1 validation error detected: Value `, ` at `, ` failed to satisfy constraint: Member must satisfy enum value set: [`, `]`. Variable parts taken from the request and the model: `<value>` is the rejected value as sent, `<member path>` is the lowerCamel member path of the offending member including the 1-based list index and the `member` hop (`target.ecsParameters.placementStrategy.1.member.type`), and `<value set>` is the enum's permitted values joined with `, `. Smithy: scheduler#PlacementStrategy.type targets scheduler#PlacementStrategyType, whose values are declared `random`, `spread`, `binpack`; the recorded AWS response renders that same set as `[binpack, random, spread]`, i.e. AWS orders the value set in the message independently of the model's declaration order (sorted), it does not echo the declaration order. The check also requires the same refusal for a value that differs from a permitted one only in case (`Spread`), confirming the enum match is case-sensitive and the same message is produced. This refusal is a field check that runs BEFORE the target-kind check, so it pre-empts `Parameters EcsParameters not supported for the target.`, which the three permitted types (`binpack`, `random`, `spread`) do reach — the emulator gets that ordering right, so only the value-set rendering is at fault here.

Emulator: returns 400 ValidationException with `1 validation error detected: Value 'least' at 'target.ecsParameters.placementStrategy.1.member.type' failed to satisfy constraint: Member must satisfy enum value set: [random, spread, binpack]` — status, error code, value, member path and all fixed text correct, but the value set is emitted in model-declaration order (`random, spread, binpack`) instead of AWS's order (`binpack, random, spread`).

Why: the error message is part of the contract. A client, test fixture or log assertion that matches on the AWS message — and any code that parses the bracketed value set to present the caller the list of permitted values — sees a string AWS never returns, so an exact-match assertion fails and a presented permitted-value list is ordered differently from production. Because this is the shared enum-violation renderer, every enum-constrained member of every scheduler operation emits the same mis-ordered value set, not just PlacementStrategy.type.

Fix: the shared field-validation message serializer in the scheduler crate — the enum-violation branch that formats `Member must satisfy enum value set: [...]` must order the value set as AWS does (sorted) rather than iterating the generated enum's declaration order. Fixing it at the renderer covers every enum-constrained member; special-casing PlacementStrategyType would leave the rest diverging.

Note: the open issue 20261127T123834Z-scheduler-five-missing-or-over-strict-target-validations.md lists this same check id under its Cause 1 (EcsParameters accepted on a non-ECS target). That cause no longer reproduces on this path — the three permitted placement-strategy types are now correctly refused with `Parameters EcsParameters not supported for the target.`, and the check proceeds past it to fail on the value-set ordering instead. This is a different root cause in a different component (the message serializer, not the target-kind check) and the suite did not report this failure as owned by that issue.

Traces: scheduler.create-schedule-ecs-placement-strategy-type-outside-enum-rejected

## Evidence
Cause 1 — scheduler.create-schedule-ecs-placement-strategy-type-outside-enum-rejected

Request: CreateSchedule(Name=<name>, GroupName=<group>, ScheduleExpression="at(2030-06-01T00:00:00)", State="DISABLED", FlexibleTimeWindow={Mode: "OFF"}, Target={Arn: <SQS queue ARN>, RoleArn: <assumable scheduler.amazonaws.com role ARN>, EcsParameters: {TaskDefinitionArn: <task-definition ARN>, PlacementStrategy: [{type: "least"}]}}) with botocore parameter_validation disabled so the value reaches the wire.

expected  400 ValidationException
          "1 validation error detected: Value 'least' at 'target.ecsParameters.placementStrategy.1.member.type' failed to satisfy constraint: Member must satisfy enum value set: [binpack, random, spread]"

got       400 ValidationException
          "1 validation error detected: Value 'least' at 'target.ecsParameters.placementStrategy.1.member.type' failed to satisfy constraint: Member must satisfy enum value set: [random, spread, binpack]"

The only difference is the order of the bracketed enum value set: the emulator emits the Smithy declaration order of scheduler#PlacementStrategyType (random, spread, binpack); AWS emits binpack, random, spread.

Fixed text of the message (a requirement): "1 validation error detected: Value ", " at ", " failed to satisfy constraint: Member must satisfy enum value set: [", "]".
Variable parts (a requirement, filled from the request/model, never from one run): the rejected value ('least' here, 'Spread' for the differently-cased case), the member path target.ecsParameters.placementStrategy.<1-based index>.member.type, and the enum's value set.
Not a requirement: the schedule/group/queue/role names and the account and region in the ARNs, which differ per run.

Controls in the same check that PASS and must keep passing: PlacementStrategy type binpack, random and spread each pass the enum check and are then refused with ValidationException "Parameters EcsParameters not supported for the target."; the differently-cased value "Spread" must be refused by the enum check with the same message template; none of the five refused schedules exists afterwards (GetSchedule answers ResourceNotFoundException "Schedule <name> does not exist." and ListSchedules lists only the queue-only schedule).

## Steps to Reproduce
1. Boot the emulator.
2. Create an SQS queue, an IAM role trusted by scheduler.amazonaws.com (with aws:SourceAccount equal to the caller account) granting sqs:SendMessage on that queue, and a schedule group.
3. Build a scheduler client with botocore Config(parameter_validation=False) so an out-of-enum value is sent on the wire instead of being refused client-side.
4. Call CreateSchedule with ScheduleExpression="at(2030-06-01T00:00:00)", State="DISABLED", FlexibleTimeWindow={"Mode": "OFF"} and Target={"Arn": <queue ARN>, "RoleArn": <role ARN>, "EcsParameters": {"TaskDefinitionArn": <any task-definition ARN>, "PlacementStrategy": [{"type": "least"}]}}.
5. Observe 400 ValidationException whose message ends "Member must satisfy enum value set: [random, spread, binpack]"; AWS ends it "[binpack, random, spread]".
6. Repeat step 4 with type="Spread" (a permitted value differing only in case) — the same message template must be returned with the same sorted value set.
7. For contrast, repeat step 4 with type="binpack", "random" and "spread": each must pass the enum check and be refused with ValidationException "Parameters EcsParameters not supported for the target."
8. Confirm no schedule was created by any refused call: GetSchedule for each name answers ResourceNotFoundException "Schedule <name> does not exist.", and ListSchedules on the group lists only the queue-only schedule.
