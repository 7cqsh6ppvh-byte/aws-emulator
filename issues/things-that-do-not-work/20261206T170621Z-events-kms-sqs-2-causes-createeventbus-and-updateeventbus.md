Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: events__kms__sqs.create-event-bus-by-key-alias-rejects-unknown-alias-and-delivers-with-known-one events__kms__sqs.update-event-bus-to-missing-key-alias-rejected-and-bus-keeps-its-key
Issue-Key: events__kms__sqs.create-event-bus-by-key-alias-rejects-unknown-alias-and-delivers-with-known-one|run#12|AssertionError|code == "ValidationException"
Issue-Key: events__kms__sqs.update-event-bus-to-missing-key-alias-rejected-and-bus-keeps-its-key|run#12|AssertionError|code == "ValidationException"
Issue-Commit: aab79f2c97be2a468af0fe1ebf562cb983288037

# events__kms__sqs: 2 causes — CreateEventBus and UpdateEventBus refuse a KmsKeyIdentifier ALIAS that names no key with the key-id wording "Parameter <arn> is not valid. Reason: Specified KMS Key does not exist." instead of AWS's "Parameter Alias <alias-arn> is not found. ... is not valid."

> _Note: this issue was identified against the code base at commit `aab79f2c97be2a468af0fe1ebf562cb983288037`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateEventBus

## Description
Two net-new root causes under the service heading events__kms__sqs. Both failing checks were reported by the replay suite WITHOUT an owning issue and WITHOUT an unimplemented-stub attribution, so both are filed here.

Cause 1 of 2: CreateEventBus given a KmsKeyIdentifier that is an ALIAS NAME for which no alias (and therefore no key) exists is refused with the correct error code but the wrong message — the emulator emits the wording AWS uses for an unresolvable KEY IDENTIFIER, not the wording it uses for an unresolvable ALIAS.
Failing check: events__kms__sqs.create-event-bus-by-key-alias-rejects-unknown-alias-and-delivers-with-known-one
AWS: Smithy (com.amazonaws.eventbridge#CreateEventBus) models input {Name @required (@length 1..256, @pattern ^[/\.\-_A-Za-z0-9]+$), KmsKeyIdentifier (@length 0..2048, @pattern ^[a-zA-Z0-9_\-/:]*$), ...}, and KmsKeyIdentifier is documented as "The identifier of the KMS customer managed key for EventBridge to use ... The identifier can be the key Amazon Resource Name (ARN), KeyId, key alias, or key alias ARN." ValidationException is not in the operation's modeled error list, so the refusal itself is service-common/recorded behavior: HTTP 400 with error code `ValidationException`. The recorded message for an alias form that resolves to nothing has FIXED text `Parameter Alias ` + <alias ARN> + ` is not found.` as its prefix and the FIXED text ` is not valid.` as its suffix, with KMS's own error text wrapped in between (that middle part varies per call and is not part of the requirement). The variable part of the prefix is the alias ARN — `arn:<partition>:kms:<region>:<account>:alias/<name>` built from the request's KmsKeyIdentifier plus the request's region and account — not a literal from any one run. The call must create nothing: a following DescribeEventBus on that name answers `ResourceNotFoundException` with a message starting `Event bus ` and ending ` does not exist.`
Emulator: verdict `mismatch`. Code is right, message is wrong: `('ValidationException', 'Parameter arn:aws:kms:us-west-2:000000000000:alias/sim2real-xsvc-buskey-979d9ca9ca96 is not valid. Reason: Specified KMS Key does not exist.')`. It drops the `Alias ` token and the `is not found.` clause entirely, treats the alias ARN as a plain `Parameter`, and appends the key-not-found reason AWS uses when a KEY ID/ARN cannot be resolved. Because the message assertion fails first, the rest of the check was not graded: that nothing was created, and that the SAME call made after kms:CreateAlias succeeds, reports DescribeEventBus KmsKeyIdentifier as the ALIAS ARN, and delivers a PutEvents entry through a rule to its SQS target unchanged.
Why: a client distinguishes "the alias you named does not exist" from "the key you named does not exist" to decide whether to create the alias or to fix the key reference; the emulator collapses both to the key-not-found wording, so error-text-driven handling and user-facing diagnostics built against AWS mis-attribute the cause. It also hides that EventBridge resolves aliases at all.
Fix: the eventbridge crate's CreateEventBus handler validation of KmsKeyIdentifier — the branch that resolves an alias form (bare `alias/<name>` or an alias ARN) must, on failure to resolve the ALIAS, raise ValidationException with the `Parameter Alias <alias-arn> is not found. <wrapped KMS error> is not valid.` message, distinct from the key-identifier branch's `Parameter <id> is not valid. Reason: Specified KMS Key does not exist.`, and must leave no event bus behind.
Traces: events__kms__sqs.create-event-bus-by-key-alias-rejects-unknown-alias-and-delivers-with-known-one

Cause 2 of 2: UpdateEventBus has the same defect on its own code path — re-keying an existing bus to a KmsKeyIdentifier alias that names no key is refused with the key-id wording instead of the alias wording.
Failing check: events__kms__sqs.update-event-bus-to-missing-key-alias-rejected-and-bus-keeps-its-key
AWS: Smithy (com.amazonaws.eventbridge#UpdateEventBus) models input {Name (@length 1..256), KmsKeyIdentifier (@length 0..2048, @pattern ^[a-zA-Z0-9_\-/:]*$), Description, DeadLetterConfig, LogConfig} with output echoing {Arn, Name, KmsKeyIdentifier, ...}; ValidationException is likewise not modeled, so the refusal is recorded behavior: HTTP 400, code `ValidationException`, message with FIXED prefix `Parameter Alias ` + <alias ARN> + ` is not found.` and FIXED suffix ` is not valid.` wrapping KMS's own error. The refusal must be a no-op: DescribeEventBus still reports the bus's previous KmsKeyIdentifier.
Emulator: verdict `mismatch`, same wording defect: `('ValidationException', 'Parameter arn:aws:kms:us-west-2:000000000000:alias/sim2real-xsvc-realias-824e87711e55 is not valid. Reason: Specified KMS Key does not exist.')`. The later legs — that the bus keeps its own key after the refusal, that the same UpdateEventBus succeeds once the alias exists, that DescribeEventBus then reports the alias ARN, and that the re-aliased bus still delivers a PutEvents entry to its rule's SQS target — were not graded.
Why: same as Cause 1, on the re-key path: a client rotating an event bus onto a new customer managed key via an alias cannot tell a missing alias from a missing key, so retry/repair logic keyed on the message text takes the wrong branch.
Fix: the eventbridge crate's UpdateEventBus handler validation of KmsKeyIdentifier — the same alias-resolution branch and the same ValidationException message, with the update left as a no-op on refusal. The two handlers are separate code paths and both must be corrected.
Traces: events__kms__sqs.update-event-bus-to-missing-key-alias-rejected-and-bus-keeps-its-key

## Evidence
Cause 1 — events__kms__sqs.create-event-bus-by-key-alias-rejects-unknown-alias-and-delivers-with-known-one
Setup: kms:CreateKey with a key policy granting events.amazonaws.com kms:GenerateDataKey*/kms:Decrypt/kms:DescribeKey conditioned on kms:EncryptionContext:aws:events:event-bus:arn and aws:SourceArn equal to the bus ARN. NO alias is created yet. Then events:CreateEventBus(Name=<bus>, KmsKeyIdentifier='alias/<name>', Tags=[...]).
Expected: ClientError with Code == 'ValidationException' and a Message whose fixed prefix is `Parameter Alias arn:aws:kms:<region>:<account>:alias/<name> is not found.` and whose fixed suffix is ` is not valid.` (KMS's own error wrapped between them). Then events:DescribeEventBus(Name=<bus>) -> Code 'ResourceNotFoundException', message starting `Event bus ` and ending ` does not exist.` Then, after kms:CreateAlias(AliasName='alias/<name>', TargetKeyId=<key arn>): the same CreateEventBus succeeds with EventBusArn == arn:aws:events:<region>:<account>:event-bus/<bus>; DescribeEventBus reports KmsKeyIdentifier == the ALIAS ARN; and one PutEvents entry on that bus reaches the rule's SQS target with id/source/detail-type/detail unchanged.
Actual: verdict mismatch at check line 143 —
  AssertionError: CreateEventBus naming an alias that names no key answered ('ValidationException', 'Parameter arn:aws:kms:us-west-2:000000000000:alias/sim2real-xsvc-buskey-979d9ca9ca96 is not valid. Reason: Specified KMS Key does not exist.')
Fixed text the emulator emits but AWS does not: `is not valid. Reason: Specified KMS Key does not exist.` as the whole tail. Fixed text AWS emits but the emulator omits: the `Alias ` qualifier before the ARN and the `is not found.` clause after it. The alias ARN itself is the only part taken from the request (plus region and account); the region `us-west-2`, the account `000000000000` and the name suffix `979d9ca9ca96` in the quoted string are per-run values, not part of the requirement.

Cause 2 — events__kms__sqs.update-event-bus-to-missing-key-alias-rejected-and-bus-keeps-its-key
Setup: a customer managed key and an event bus already created with that key as KmsKeyIdentifier; then events:UpdateEventBus(Name=<bus>, KmsKeyIdentifier='alias/<name>') for an alias that does not exist.
Expected: Code 'ValidationException' with Message prefix `Parameter Alias arn:aws:kms:<region>:<account>:alias/<name> is not found.` and suffix ` is not valid.`; DescribeEventBus still reports the bus's ORIGINAL key ARN; after kms:CreateAlias the same UpdateEventBus succeeds and DescribeEventBus settles on the alias ARN; a PutEvents entry still reaches the rule's SQS queue with the same id and detail.
Actual: verdict mismatch at check line 135 —
  AssertionError: UpdateEventBus to a missing alias answered ('ValidationException', 'Parameter arn:aws:kms:us-west-2:000000000000:alias/sim2real-xsvc-realias-824e87711e55 is not valid. Reason: Specified KMS Key does not exist.')
Same divergence: correct HTTP 400 / ValidationException code, AWS's alias-not-found wording replaced by the key-not-found wording. Whether the refusal left the bus's key untouched was not graded, because the message assertion precedes it.

## Steps to Reproduce
Cause 1 (CreateEventBus):
1. Boot the emulator. kms:CreateKey (any policy) -> note <key arn>. Do NOT create an alias.
2. events:CreateEventBus(Name=<bus>, KmsKeyIdentifier='alias/<name>').
   Expect: HTTP 400, Code 'ValidationException', Message starting `Parameter Alias arn:aws:kms:<region>:<account>:alias/<name> is not found.` and ending ` is not valid.`
   Observe: Message `Parameter arn:aws:kms:<region>:<account>:alias/<name> is not valid. Reason: Specified KMS Key does not exist.`
3. events:DescribeEventBus(Name=<bus>) -> expect Code 'ResourceNotFoundException', message starting `Event bus ` and ending ` does not exist.` (nothing created by the refused call).
4. kms:CreateAlias(AliasName='alias/<name>', TargetKeyId=<key arn>); repeat step 2 -> expect success, EventBusArn arn:aws:events:<region>:<account>:event-bus/<bus>, and events:DescribeEventBus reporting KmsKeyIdentifier == arn:aws:kms:<region>:<account>:alias/<name>.
5. events:PutRule on that bus + events:PutTargets to an SQS queue (queue Policy allowing events.amazonaws.com for the rule ARN); events:PutEvents one entry -> expect FailedEntryCount 0 and the event delivered with its id/source/detail-type/detail unchanged.

Cause 2 (UpdateEventBus):
1. kms:CreateKey -> <key arn>; events:CreateEventBus(Name=<bus>, KmsKeyIdentifier=<key arn>).
2. events:UpdateEventBus(Name=<bus>, KmsKeyIdentifier='alias/<name>') for an alias that does not exist.
   Expect: HTTP 400, Code 'ValidationException', Message starting `Parameter Alias arn:aws:kms:<region>:<account>:alias/<name> is not found.` and ending ` is not valid.`
   Observe: Message `Parameter arn:aws:kms:<region>:<account>:alias/<name> is not valid. Reason: Specified KMS Key does not exist.`
3. events:DescribeEventBus(Name=<bus>) -> expect KmsKeyIdentifier still == <key arn> (the refusal is a no-op).
4. kms:CreateAlias(AliasName='alias/<name>', TargetKeyId=<key arn>); repeat step 2 -> expect success and DescribeEventBus settling on arn:aws:kms:<region>:<account>:alias/<name>; a PutEvents entry on the bus still reaches the rule's SQS target unchanged.
Replay the two check ids in trace_ids to confirm a fix.
