Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudformation__sagemaker.cfn-notebook-lifecycle-config-round-trip
Issue-Key: sagemaker|DescribeNotebookInstanceLifecycleConfig|ValidationException
Issue-Commit: 2367485e2bbb391ca7dee2c626db595c9a10d86f

# cloudformation__sagemaker: DescribeNotebookInstanceLifecycleConfig's not-found refusal uses emulator-authored wording instead of AWS's "Unable to describe Notebook Instance Lifecycle Config '<arn>'. (Details: ...)" sentence

> _Note: this issue was identified against the code base at commit `2367485e2bbb391ca7dee2c626db595c9a10d86f`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeNotebookInstanceLifecycleConfig

## Description
One net-new root cause in the SageMaker notebook-instance-lifecycle-config read path, surfaced by the CloudFormation round-trip check that deletes the stack and then re-reads the config.

Cause 1 of 1: the ValidationException message SageMaker returns for a lifecycle-configuration name that nothing is stored under is worded by the emulator rather than by AWS.
Failing check ids: cloudformation__sagemaker.cfn-notebook-lifecycle-config-round-trip

AWS:      Smithy (services/service-com-amazonaws-sagemaker-sagemaker/smithy-model/com-amazonaws-sagemaker-sagemaker.json): DescribeNotebookInstanceLifecycleConfig declares NO modeled errors, and its only input member is NotebookInstanceLifecycleConfigName (NotebookInstanceLifecycleConfigName, len 0..63, pattern ^[a-zA-Z0-9](-*[a-zA-Z0-9])*$, required). So the model says nothing about the not-found refusal; recorded behavior only. The recording shows the common SageMaker ValidationException (HTTP 400) whose message template is the fixed text `Unable to describe Notebook Instance Lifecycle Config '` + <arn> + `'. (Details: Notebook Instance Lifecycle Config does not exist.)` — i.e. the fixed sentence `Unable to describe Notebook Instance Lifecycle Config '…'. (Details: Notebook Instance Lifecycle Config does not exist.)`, with the single variable part being the FULL lifecycle-configuration ARN (arn:<partition>:sagemaker:<region>:<account>:notebook-instance-lifecycle-config/<name>) derived from the request's name and the caller's partition/region/account, wrapped in SINGLE quotes.

Emulator: same error code and status (ValidationException), but the message is `Could not find notebook instance lifecycle configuration "<arn>".` — different fixed text entirely, and the ARN is wrapped in DOUBLE quotes with no `(Details: …)` clause. The emulator does compute the right ARN; only the sentence around it diverges. Replay output: expected ('ValidationException', "Unable to describe Notebook Instance Lifecycle Config '<arn>'. (Details: Notebook Instance Lifecycle Config does not exist.)"), got ('ValidationException', 'Could not find notebook instance lifecycle configuration "<arn>".').

Why:     a client that reads SageMaker refusal text — a CloudFormation custom-resource handler, a CDK/retry wrapper, a log-scraping runbook or any test that asserts on the documented sentence — cannot recognise the "does not exist" condition. AWS's wording carries the `(Details: …)` clause that distinguishes "the config is gone" from other describe failures, and the emulator drops it, so error-class discrimination that works against AWS silently fails here. The same helper is shared with the update path that resolves the same name, so every refusal for an unknown lifecycle-configuration name is wrong, not just the describe.

Fix:      the shared refusal-message builder in this service's state module — crate::state::notebook_instance_lifecycle_config_not_found, which the DescribeNotebookInstanceLifecycleConfig handler calls through crate::scaffolded::Scaffolded::validation. It must emit AWS's fixed sentence, single-quoting the computed ARN and appending the `(Details: Notebook Instance Lifecycle Config does not exist.)` clause. Every caller of that helper inherits the fix.

Note on neighbouring open issues: 20261115T220701Z-cloudformation-sagemaker-ref-on-aws-sagemaker-notebookinstancelifecycleconfig-resolves-to-the.md covers Ref on AWS::SageMaker::NotebookInstanceLifecycleConfig resolving to the name rather than the ARN — a different cause, and this check now gets past that assertion and fails later, on the post-delete refusal text. 20261113T114936Z-cloudformation-sagemaker-a-resource-handler-s-failure-reason.md covers a CloudFormation handler-reason suffix, not a SageMaker refusal message. Neither covers this cause.

Traces:   cloudformation__sagemaker.cfn-notebook-lifecycle-config-round-trip (mismatch). Handler: services/service-com-amazonaws-sagemaker-sagemaker/src/ops/describe_notebook_instance_lifecycle_config.rs lines 148-160 (the `else` arm that constructs the refusal).

## Evidence
Failing check: [mismatch] cloudformation__sagemaker.cfn-notebook-lifecycle-config-round-trip

Assertion site: check_cloudformation__sagemaker_cfn_notebook_lifecycle_config_round_trip.py line 221 -> expect_error(...) -> line 138 `assert got == (code, message)`.

AssertionError:
  expected ('ValidationException', "Unable to describe Notebook Instance Lifecycle Config 'arn:aws:sagemaker:<region>:<account>:notebook-instance-lifecycle-config/<config-name>'. (Details: Notebook Instance Lifecycle Config does not exist.)")
  got      ('ValidationException', 'Could not find notebook instance lifecycle configuration "arn:aws:sagemaker:<region>:<account>:notebook-instance-lifecycle-config/<config-name>".')

(The ARN, region, account and generated config name are per-run values that fill the template; they are not part of the requirement. The requirement is the fixed text and the single-quoted ARN.)

Expected (AWS) message template, as the check encodes it:
  "Unable to describe Notebook Instance Lifecycle Config '{arn}'. (Details: Notebook Instance Lifecycle Config does not exist.)"
  fixed text: everything outside {arn}
  variable: {arn} = arn:<partition>:sagemaker:<region>:<account>:notebook-instance-lifecycle-config/<NotebookInstanceLifecycleConfigName from the request>

Actual (emulator) message template:
  "Could not find notebook instance lifecycle configuration \"{arn}\"."

HTTP status and error code agree (400 / ValidationException); only the message diverges.

Emulator source of the divergent sentence:
  services/service-com-amazonaws-sagemaker-sagemaker/src/ops/describe_notebook_instance_lifecycle_config.rs:154-159
    return Err(crate::scaffolded::Scaffolded::validation(
        crate::state::notebook_instance_lifecycle_config_not_found(
            &crate::state::request_region(ctx),
            &input.notebook_instance_lifecycle_config_name,
        ),
    ));
  The handler's own doc comment notes the sentence is "shared with the update that resolves the same name", so the same wrong wording is served on more than one path.

Smithy: DescribeNotebookInstanceLifecycleConfig declares no modeled errors, so the refusal is the service-common ValidationException; the message is therefore recorded behavior only.

## Steps to Reproduce
1. git_clone the repo and run the behavioral suite.
2. Replay check cloudformation__sagemaker.cfn-notebook-lifecycle-config-round-trip.
   Equivalently, by hand against the emulator:
   a. CreateStack with a template declaring one AWS::SageMaker::NotebookInstanceLifecycleConfig whose NotebookInstanceLifecycleConfigName is a fresh name N and whose OnCreate is [{Content: <base64 script>}]; wait for CREATE_COMPLETE.
   b. Confirm sagemaker DescribeNotebookInstanceLifecycleConfig(NotebookInstanceLifecycleConfigName=N) succeeds and reports the ARN A = arn:aws:sagemaker:<region>:<account>:notebook-instance-lifecycle-config/N.
   c. DeleteStack and wait for DELETE_COMPLETE.
   d. Call sagemaker DescribeNotebookInstanceLifecycleConfig(NotebookInstanceLifecycleConfigName=N) again.
3. Observe the refusal. Expected (AWS): HTTP 400, code ValidationException, message "Unable to describe Notebook Instance Lifecycle Config '<A>'. (Details: Notebook Instance Lifecycle Config does not exist.)". Actual: HTTP 400, code ValidationException, message 'Could not find notebook instance lifecycle configuration "<A>".'
4. Step (d) can be reproduced on its own with any name that was never created — no stack is required to see the wrong sentence.
