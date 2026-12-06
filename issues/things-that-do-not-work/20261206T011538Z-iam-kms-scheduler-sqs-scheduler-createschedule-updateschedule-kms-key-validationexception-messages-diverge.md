Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: iam__kms__scheduler__sqs.create-schedule-asymmetric-kms-key-rejected iam__kms__scheduler__sqs.create-schedule-disabled-kms-key-rejected-until-enabled
Issue-Key: iam__kms__scheduler__sqs.create-schedule-asymmetric-kms-key-rejected|_names_asymmetric_key#16|AssertionError|assert message.startswith("The KMS key ") and message.endswith(
Issue-Key: iam__kms__scheduler__sqs.create-schedule-disabled-kms-key-rejected-until-enabled|run#22|AssertionError|assert message.startswith("The KMS key ") and message.endswith(
Issue-Commit: 0bc879de699afce18ca0a0b48d76aa47b4d6bcbc

# scheduler: CreateSchedule/UpdateSchedule KMS-key ValidationException messages diverge from AWS — asymmetric-key text drops "your data at rest", disabled-key text drops "that" and appends a sentence AWS does not send

> _Note: this issue was identified against the code base at commit `0bc879de699afce18ca0a0b48d76aa47b4d6bcbc`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateSchedule

## Description
2 net-new causes in EventBridge Scheduler's KMS-key validation on CreateSchedule and UpdateSchedule. Both refusals are raised with the right class and the right HTTP status (ValidationException / HTTP 400) and no schedule is created, so the defect is confined to the message text the refusal carries. In both cases the emulator emits a message whose fixed text is not the fixed text AWS emits, so a client that matches on the refusal text (or a user reading it) is misled about the rule that was violated.

Cause 1 of 2: asymmetric KMS key on CreateSchedule/UpdateSchedule — wrong fixed tail.
AWS:      Smithy (services/service-com-amazonaws-scheduler-awschronosservice): CreateSchedule.KmsKeyArn (pattern ^arn:aws[a-z-]*:kms:[a-z0-9\-]+:\d{12}:(key|alias)\/[0-9a-zA-Z-_]*$) and UpdateSchedule.KmsKeyArn; both operations model error ValidationException, errorKind client, httpError 400. The model does not state the key-spec rule, so for the message this is recorded behavior only: AWS refuses an ENCRYPT_DECRYPT RSA_2048 key with ValidationException whose message is "The KMS key <key-arn> you provided is an asymmetric key. EventBridge Scheduler requires symmetric keys to encrypt and decrypt your data at rest." Fixed text: the leading "The KMS key " and the trailing " you provided is an asymmetric key. EventBridge Scheduler requires symmetric keys to encrypt and decrypt your data at rest."; the single variable part is the key ARN taken from the request's KmsKeyArn. (Scheduler documents the symmetric-only rule at https://docs.aws.amazon.com/scheduler/latest/UserGuide/encryption-rest.html .)
Emulator: answers ValidationException, but the message reads "The KMS key <key-arn> you provided is an asymmetric key. EventBridge Scheduler requires symmetric keys to encrypt and decrypt data." — the fixed tail ends "...to encrypt and decrypt data." instead of "...to encrypt and decrypt your data at rest.", dropping "your" and " at rest".
Why:      a client (or a CDK/CLI wrapper, or a test) that matches the documented refusal sentence — the very suffix AWS guarantees — does not recognise the emulator's refusal, so it cannot distinguish "key is asymmetric" from any other ValidationException and surfaces an unrecognised error instead of the key-spec guidance.
Fix:      the KMS-key validation of the scheduler CreateSchedule/UpdateSchedule handlers, in the branch that builds the asymmetric-key ValidationException message; the trailing fixed text must be emitted verbatim with the request's KmsKeyArn interpolated.
Traces:   iam__kms__scheduler__sqs.create-schedule-asymmetric-kms-key-rejected (the same check also exercises the UpdateSchedule twin, which must carry the identical text).

Cause 2 of 2: disabled symmetric KMS key on CreateSchedule — wrong fixed text plus an extra sentence.
AWS:      Smithy: CreateSchedule models ValidationException, errorKind client, httpError 400. The disabled-key rule is not in the model, so for the message this is recorded behavior only: AWS refuses a SYMMETRIC_DEFAULT customer managed key that is in KeyState Disabled with ValidationException whose message is exactly "The KMS key <key-arn> that you provided is disabled." Fixed text: the leading "The KMS key " and the trailing " that you provided is disabled." — one sentence, no further guidance sentence; the single variable part is the key ARN from the request's KmsKeyArn. Once the key is re-enabled the identical request is accepted and the schedule reports that key as KmsKeyArn.
Emulator: answers ValidationException, but the message reads "The KMS key <key-arn> you provided is disabled. EventBridge Scheduler requires enabled keys to encrypt and decrypt data." — it drops the fixed word "that" before "you provided" and appends a second sentence ("EventBridge Scheduler requires enabled keys to encrypt and decrypt data.") that AWS does not send for this error class. Note this is a different fixed text from Cause 1: the emulator appears to render both key-state failures from one shared "EventBridge Scheduler requires ... to encrypt and decrypt data" template, which is wrong for both.
Why:      a client matching AWS's exact disabled-key sentence fails to classify the refusal, so an operator is not told to re-enable the key; and because the emulator pads the message with a sentence AWS never sends, text-equality assertions and log-scrapers built against AWS diverge even where the leading clause matches.
Fix:      the KMS-key validation of the scheduler CreateSchedule handler (shared with UpdateSchedule), in the branch that builds the disabled-key ValidationException message; emit the single AWS sentence with the request's KmsKeyArn interpolated and no appended guidance clause.
Traces:   iam__kms__scheduler__sqs.create-schedule-disabled-kms-key-rejected-until-enabled.

No open issue covers either cause: the open scheduler issues concern target validation (20261127T123834Z-scheduler-five-missing-or-over-strict-target-validations.md), SqsParameters matching, universal read-only MQ targets (20261127T094848Z-iam-mq-scheduler-...), and the enum-value ordering inside a different ValidationException message (20261205T085211Z-scheduler-the-validationexception-enum-value-set-in-createschedule.md). None of them touches the KmsKeyArn key-spec or key-state refusal text.

## Evidence
Cause 1 — iam__kms__scheduler__sqs.create-schedule-asymmetric-kms-key-rejected (verdict: mismatch)
  Request: scheduler CreateSchedule, KmsKeyArn = ARN of a KMS key created with KeySpec=RSA_2048, KeyUsage=ENCRYPT_DECRYPT; ScheduleExpression "rate(12 hours)", State DISABLED, FlexibleTimeWindow.Mode OFF, SQS-queue Target with an assumable RoleArn.
  Expected (AWS): HTTP 400, Code ValidationException, Message = "The KMS key " + <the request's KmsKeyArn> + " you provided is an asymmetric key. EventBridge Scheduler requires symmetric keys to encrypt and decrypt your data at rest."
  Actual (emulator): Code ValidationException, Message = "The KMS key <kms key arn> you provided is an asymmetric key. EventBridge Scheduler requires symmetric keys to encrypt and decrypt data."
  Assertion that failed: message.startswith("The KMS key ") and message.endswith(" you provided is an asymmetric key. EventBridge Scheduler requires symmetric keys to encrypt and decrypt your data at rest.") -> AssertionError "CreateSchedule refusal of the RSA_2048 key reads '...to encrypt and decrypt data.'"
  Diverging part: only the fixed tail. "...decrypt data." (emulator) vs "...decrypt your data at rest." (AWS). The key ARN itself is a per-run value and is NOT the divergence — it is the variable slot and the emulator does interpolate it.

Cause 2 — iam__kms__scheduler__sqs.create-schedule-disabled-kms-key-rejected-until-enabled (verdict: mismatch)
  Request: kms CreateKey (SYMMETRIC_DEFAULT default) -> kms DisableKey -> key reaches KeyState "Disabled" -> scheduler CreateSchedule with that KmsKeyArn, ScheduleExpression "rate(1 day)", State DISABLED, FlexibleTimeWindow.Mode OFF, SQS-queue Target with a RoleArn already proven assumable on a key-less schedule.
  Expected (AWS): HTTP 400, Code ValidationException, Message = "The KMS key " + <the request's KmsKeyArn> + " that you provided is disabled." (one sentence, nothing after it).
  Actual (emulator): Code ValidationException, Message = "The KMS key <kms key arn> you provided is disabled. EventBridge Scheduler requires enabled keys to encrypt and decrypt data."
  Assertion that failed: message.startswith("The KMS key ") and message.endswith(" that you provided is disabled.") -> AssertionError "the disabled-key refusal reads 'The KMS key ... you provided is disabled. EventBridge Scheduler requires enabled keys to encrypt and decrypt data.'"
  Diverging parts: the fixed word "that" is missing before "you provided", and a whole second sentence is appended that AWS does not send for this error class.

For both causes the surrounding behaviour already matches AWS and is not part of the finding: the call is refused (not accepted), the class is ValidationException, no schedule is created (GetSchedule of the refused name answers ResourceNotFoundException with "Schedule <name> does not exist."), the refused UpdateSchedule leaves the existing schedule's symmetric KmsKeyArn untouched, and re-enabling the key makes the identical CreateSchedule succeed. Only the refusal message text diverges.

## Steps to Reproduce
Cause 1 (asymmetric key):
1. kms CreateKey with KeySpec=RSA_2048, KeyUsage=ENCRYPT_DECRYPT; take KeyMetadata.Arn as RSA_ARN. Also create a SYMMETRIC_DEFAULT key; take its Arn as SYM_ARN.
2. sqs CreateQueue; read its QueueArn. iam CreateRole trusting scheduler.amazonaws.com with an inline policy allowing sqs:SendMessage on the queue and kms:Decrypt on SYM_ARN; take its role ARN.
3. scheduler CreateSchedule with Name=<any>, KmsKeyArn=SYM_ARN, ScheduleExpression="rate(12 hours)", State=DISABLED, FlexibleTimeWindow={Mode: OFF}, Target={Arn: <queue arn>, RoleArn: <role arn>, Input: "asym-probe"} — expect success.
4. scheduler CreateSchedule with a fresh Name and the same body but KmsKeyArn=RSA_ARN.
   -> Expect HTTP 400 ValidationException with Message "The KMS key <RSA_ARN> you provided is an asymmetric key. EventBridge Scheduler requires symmetric keys to encrypt and decrypt your data at rest."
   -> Emulator ends the message "...to encrypt and decrypt data." instead.
5. scheduler UpdateSchedule on the schedule from step 3 with KmsKeyArn=RSA_ARN — the same message must be produced; the emulator shows the same divergence.

Cause 2 (disabled key):
1. kms CreateKey (default SYMMETRIC_DEFAULT); take KeyId and KeyMetadata.Arn as KEY_ARN.
2. sqs CreateQueue; read its QueueArn. iam CreateRole trusting scheduler.amazonaws.com with sqs:SendMessage on the queue and kms:Decrypt on KEY_ARN.
3. scheduler CreateSchedule WITHOUT KmsKeyArn to confirm the role is assumable.
4. kms DisableKey(KeyId); poll kms DescribeKey until KeyMetadata.KeyState == "Disabled".
5. scheduler CreateSchedule with Name=<fresh>, KmsKeyArn=KEY_ARN, ScheduleExpression="rate(1 day)", State=DISABLED, FlexibleTimeWindow={Mode: OFF}, Target={Arn: <queue arn>, RoleArn: <role arn>, Input: "disabled-key-probe"}.
   -> Expect HTTP 400 ValidationException with Message exactly "The KMS key <KEY_ARN> that you provided is disabled."
   -> Emulator answers "The KMS key <KEY_ARN> you provided is disabled. EventBridge Scheduler requires enabled keys to encrypt and decrypt data."
6. kms EnableKey(KeyId), poll until KeyState == "Enabled", then re-issue the step-5 CreateSchedule — it succeeds and GetSchedule reports KmsKeyArn == KEY_ARN (this part already matches AWS).
