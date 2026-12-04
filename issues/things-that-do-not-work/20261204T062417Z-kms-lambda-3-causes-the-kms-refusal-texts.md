Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: kms__lambda.create-function-with-a-kms-key-pending-deletion-rejected-until-deletion-is-cancelled kms__lambda.durable-config-update-naming-a-disabled-kms-key-rejected kms__lambda.durable-execution-data-refused-to-a-caller-without-kms-decrypt
Issue-Key: kms__lambda.create-function-with-a-kms-key-pending-deletion-rejected-until-deletion-is-cancelled|run#27|AssertionError|assert got == (
Issue-Key: kms__lambda.durable-config-update-naming-a-disabled-kms-key-rejected|run#34|AssertionError|assert got == ("InvalidParameterValueException", _DISABLED.format(key=key_arn)), (
Issue-Key: kms__lambda.durable-execution-data-refused-to-a-caller-without-kms-decrypt|run#24|AssertionError|assert msg.startswith(head) and msg.endswith(tail), (
Issue-Commit: 1050cb17ad4f9cab5baedb2b1742b1bae7a74b1e

# kms__lambda: 3 causes — the KMS refusal texts of CreateFunction, the DurableConfig update and the durable-execution data read are the emulator's own wording, not AWS's

> _Note: this issue was identified against the code base at commit `1050cb17ad4f9cab5baedb2b1742b1bae7a74b1e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
UpdateFunctionConfiguration

## Description
REOPENS 20261127T103003Z-kms-lambda-5-causes-kms-key-state-is.md: its fix left the call refused. That issue's Causes 1, 2 and 5 carried exactly these three check ids; the key-state and authorization checks it asked for now happen and the error CODES are right, but each refusal carries an emulator-authored message instead of the one AWS serves, so all three checks still fail. Three causes, each grounded in a failing behavioral check.

Cause 1 of 3: CreateFunction's refusal for a KMSKeyArn whose key is pending deletion names the wrong KMS operation and is re-worded.
  AWS: Smithy (lambda): CreateFunction raises InvalidParameterValueException @httpError 400. Recorded behavior: the message is the fixed text "Lambda was unable to encrypt your environment variables because the KMS key used is an invalid state for Encrypt. Please check your KMS key settings.KMS Exception: KMSInvalidStateException KMS Message: " + <the key ARN from the request> + " is pending deletion." — note that "KMS Exception:" follows "settings." with NO separating space, and that "KMSInvalidStateException" is followed by one space before "KMS Message:". The only variable part is the key ARN.
  Emulator: same code and status, message "Lambda was unable to configure your environment variables because the KMS key is invalid for CreateGrant. Please check your KMS key settings. KMS Exception: KMSInvalidStateExceptionKMS Message: <key-arn> is pending deletion." — it says "configure" for "encrypt", "is invalid for CreateGrant" for "is an invalid state for Encrypt", inserts a space before "KMS Exception:" and drops the space after "KMSInvalidStateException".
  Why: the refusal tells the caller the wrong KMS operation failed (CreateGrant instead of Encrypt), so an operator reading it looks at the wrong key-policy action, and clients matching the message do not recognise it.
  Fix: the lambda CreateFunction handler's KMS refusal text for the environment-variable key.
  Traces: kms__lambda.create-function-with-a-kms-key-pending-deletion-rejected-until-deletion-is-cancelled (check line 210).

Cause 2 of 3: the DurableConfig.KMSKeyArn disabled-key refusal is emulator prose instead of Lambda's KMS sentence.
  AWS: Smithy (lambda): UpdateFunctionConfiguration raises InvalidParameterValueException @httpError 400. Recorded behavior: the message is "Lambda was unable to configure your durable function because the specified KMS key " + <the key ARN from the request> + " is disabled. Please check your KMS key settings. KMS Exception: DescribeKey KMS Message: Key is disabled" (fixed text apart from the key ARN), and the function's DurableConfig keeps no KMSKeyArn afterwards.
  Emulator: the code is right, the message is "The DurableConfig.KMSKeyArn value <key-arn> is not enabled (key state: Disabled). Durable Functions require an enabled KMS key." — the emulator's own sentence, naming the member and the key state instead of the failed KMS call.
  Why: the refusal does not say which KMS call failed or why, so it cannot be handled or matched like AWS's, and it leaks an emulator-specific diagnostic shape into client code.
  Fix: the UpdateFunctionConfiguration handler's DurableConfig KMS validation refusal text.
  Traces: kms__lambda.durable-config-update-naming-a-disabled-kms-key-rejected (check line 268).

Cause 3 of 3: the durable-execution data read's KMS access-denied message is in the past tense where AWS uses the present.
  AWS: Smithy (lambda): GetDurableExecution / GetDurableExecutionHistory raise KMSAccessDeniedException @httpError 502. Recorded behavior: for a caller holding no kms:Decrypt on the function's durable key, reading with IncludeExecutionData=true is refused KMSAccessDeniedException whose message begins with the fixed text "Lambda was unable to access your execution data because KMS access is denied. Check the KMS key configured in the function's durable config. KMS Exception: AccessDeniedException KMS Message: User: arn:" and ends with " is not authorized to perform: kms:Decrypt on resource: " + <the key ARN> + " because no identity-based policy allows the kms:Decrypt action", the middle naming the caller's own assumed-role session.
  Emulator: the code, the status, the caller's session and the whole tail are right, but the fixed head reads "...because KMS access was denied." instead of "...because KMS access is denied." — one word of the fixed text diverges, on both operations.
  Why: the message is a requirement of the error class; a client or operator matching Lambda's documented KMS refusal text does not match the emulator's.
  Fix: the durable-execution read handlers' KMS access-denied message (shared by GetDurableExecution and GetDurableExecutionHistory).
  Traces: kms__lambda.durable-execution-data-refused-to-a-caller-without-kms-decrypt (check line 345).

## Evidence
Cause 1 — kms__lambda.create-function-with-a-kms-key-pending-deletion-rejected-until-deletion-is-cancelled: AssertionError: a key pending deletion gave ('InvalidParameterValueException', 'Lambda was unable to configure your environment variables because the KMS key is invalid for CreateGrant. Please check your KMS key settings. KMS Exception: KMSInvalidStateExceptionKMS Message: arn:aws:kms:<region>:<account>:key/<key-id> is pending deletion.'). The check grades ('InvalidParameterValueException', 'Lambda was unable to encrypt your environment variables because the KMS key used is an invalid state for Encrypt. Please check your KMS key settings.KMS Exception: KMSInvalidStateException KMS Message: <key-arn> is pending deletion.').

Cause 2 — kms__lambda.durable-config-update-naming-a-disabled-kms-key-rejected: AssertionError: the update naming a disabled key answered code 'InvalidParameterValueException' message 'The DurableConfig.KMSKeyArn value <key> is not enabled (key state: Disabled). Durable Functions require an enabled KMS key.'. The check grades the message 'Lambda was unable to configure your durable function because the specified KMS key <key> is disabled. Please check your KMS key settings. KMS Exception: DescribeKey KMS Message: Key is disabled'.

Cause 3 — kms__lambda.durable-execution-data-refused-to-a-caller-without-kms-decrypt: AssertionError: get_durable_execution refusal message was not the KMS access-denied text for this key: "Lambda was unable to access your execution data because KMS access was denied. Check the KMS key configured in the function's durable config. KMS Exception: AccessDeniedException KMS Message: User: arn:aws:sts::<account>:assumed-role/<role>/durable-reader is not authorized to perform: kms:Decrypt on resource: <key-arn> because no identity-based policy allows the kms:Decrypt action". The graded head is '...because KMS access is denied. ...'. Key ARNs, account ids and role names in all three are per-run values; the fixed sentences are the requirement.

## Steps to Reproduce
1. Cause 1: kms.create_key (symmetric), kms.schedule_key_deletion(PendingWindowInDays=7), then lambda.create_function(..., KMSKeyArn=<that key ARN>) -> expect InvalidParameterValueException with AWS's Encrypt sentence; observe the CreateGrant wording. (GetFunction still answers ResourceNotFoundException, as AWS does.)
2. Cause 2: create a durable function, kms.disable_key, then lambda.update_function_configuration(FunctionName=..., DurableConfig={'ExecutionTimeout':300,'RetentionPeriodInDays':1,'KMSKeyArn':<disabled key>}) -> expect InvalidParameterValueException with the "unable to configure your durable function ... KMS Exception: DescribeKey KMS Message: Key is disabled" sentence; observe the emulator's "is not enabled (key state: Disabled)" prose.
3. Cause 3: run a durable execution on a function with a customer durable key, then as a role holding no kms:Decrypt on that key call get_durable_execution and get_durable_execution_history with IncludeExecutionData=True -> expect KMSAccessDeniedException whose message starts "Lambda was unable to access your execution data because KMS access is denied. ..."; observe "... because KMS access was denied. ...".
