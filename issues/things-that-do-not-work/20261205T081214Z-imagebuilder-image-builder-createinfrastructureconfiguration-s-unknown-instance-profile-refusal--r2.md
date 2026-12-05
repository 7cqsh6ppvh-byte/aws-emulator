Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: imagebuilder.create-infrastructure-configuration-invalid-instance-profile-rejected
Issue-Shape-Id: com.amazonaws.imagebuilder#imagebuilder
Issue-Key: imagebuilder.create-infrastructure-configuration-invalid-instance-profile-rejected|run#7|AssertionError|assert msg == expected, f"expected message {expected!r}, got {msg!r}"
Issue-Commit: 0a33c27b3daf2120e5b5336c3d0dbbbe0c26f22a

# Image Builder CreateInfrastructureConfiguration's unknown-instance-profile refusal uses the "value supplied for parameter" prefix instead of AWS's "Invalid parameter value for <member>:" wording

> _Note: this issue was identified against the code base at commit `0a33c27b3daf2120e5b5336c3d0dbbbe0c26f22a`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateInfrastructureConfiguration

## Description
One net-new cause on the imagebuilder emulator: the invalid-parameter-value refusal message template for CreateInfrastructureConfiguration is not the one AWS words this refusal with.

Cause 1 of 1: CreateInfrastructureConfiguration with an instanceProfileName that names no IAM instance profile of the account is refused with the correct status and the correct error class, but with the wrong message template.

  AWS: Smithy (services/service-com-amazonaws-imagebuilder-imagebuilder/smithy-model/com-amazonaws-imagebuilder-imagebuilder.json): CreateInfrastructureConfiguration is PUT /CreateInfrastructureConfiguration, success 200; instanceProfileName is @required, target InstanceProfileNameType, @length min 1 max 256, @pattern ^[\w+=,.@-]+$, documented as "The instance profile to associate with the instance used to customize your Amazon EC2 AMI. The instance profile must exist in your account." The model constrains only the SHAPE of the name, so whether a profile exists under it is not a modelled constraint; the refusal class is InvalidParameterValueException (client error, httpError 400, "The value that you provided for the specified parameter is invalid."), which this operation's own error list does not declare and the service models as a shape. The model says nothing about message text, so the wording is recorded behavior only: the recording this check replays shows HTTP 400, error code InvalidParameterValueException, message "Invalid parameter value for instanceProfileName: The provided instance profile does not exist. Please specify a different instance profile and try again." Its FIXED text is the prefix template "Invalid parameter value for <member>: " followed by the parameter-specific requirement sentence "The provided instance profile does not exist. Please specify a different instance profile and try again." Its only VARIABLE part is <member>, the offending input member name taken from the request — here instanceProfileName. No per-run value (request id, generated name, timestamp) participates in the message, and the rejected value itself is withheld.

  Emulator: same HTTP 400 and same error code InvalidParameterValueException (correct), but the message is "The value supplied for parameter 'instanceProfileName' is not valid. The provided instance profile does not exist. Please specify a different instance profile and try again." — it replaces the "Invalid parameter value for <member>: " prefix with the sentence form "The value supplied for parameter '<member>' is not valid. ". The trailing requirement sentence is correct; only the leading template diverges. The effect-absent and positive-control assertions of the check are not reached, so nothing is reported about them.

  Why: a client that reads or matches the refusal text — an operator reading a log, a CLI user, or tooling that regex-matches the invalid-parameter sentence to extract which parameter was rejected — sees text that real Image Builder never emits. A retry loop that would correct the instance profile keyed on the "Invalid parameter value for <member>:" prefix sees no match and treats a precisely-attributed parameter failure as opaque. Because the status and error class are right, the divergence is invisible to code that inspects only those.

  Fix: the shared invalid-parameter-value message formatter this service refuses a parameter's value through, which the CreateInfrastructureConfiguration instance-profile validation path calls — it must emit the AWS prefix template with the member name interpolated, leaving the requirement sentence unchanged, and every invalid-parameter refusal of the service should share that one template so the wording cannot drift per operation.

  NOTE for the fixer — this template is contested between corpora and has already oscillated. The fixed wire issue 20261125T214657Z-imagebuilder-image-builder-invalid-parameter-refusal-uses-a-colon.md required the OPPOSITE template ("The value supplied for parameter '<member>' is not valid. …") for the very same refusal, and the open wire issue 20261202T164322Z-imagebuilder-image-builder-workflow-build-version-listings-and-infrastructure.md restates that requirement as its Cause 3; the earlier fixed issue 20261125T044832Z-imagebuilder-image-builder-createinfrastructureconfiguration-s-unknown-instance-profile-refusal.md required the template this behavioral check requires. Neither of those issues owns this check's replay key, so this finding is filed on its own, but the two requirements cannot both be satisfied by one unconditional format string: resolve the contradiction (e.g. decide which recording is authoritative for this refusal) rather than flipping the formatter again and breaking the other corpus.

  Traces: imagebuilder.create-infrastructure-configuration-invalid-instance-profile-rejected (behavioral check, group error-semantics).

## Evidence
Replayed simparity-behavioral-aws-v1 against the booted emulator (83/114 passed, 72.8%; emulator serving — bootstrap_signal false). Net-new imagebuilder failure:

[mismatch] imagebuilder.create-infrastructure-configuration-invalid-instance-profile-rejected
  check_imagebuilder_create_infrastructure_configuration_invalid_instance_profile_rejected.py line 36:
  AssertionError: expected message 'Invalid parameter value for instanceProfileName: The provided instance profile does not exist. Please specify a different instance profile and try again.', got "The value supplied for parameter 'instanceProfileName' is not valid. The provided instance profile does not exist. Please specify a different instance profile and try again."

The check's preceding assertion passed: the error Code is InvalidParameterValueException as AWS returns, and the refusal is an HTTP 400. Only $.message diverges.

Fixed text vs variable parts of the required message: fixed text is "Invalid parameter value for " + <member> + ": " plus the requirement sentence "The provided instance profile does not exist. Please specify a different instance profile and try again."; the single variable part is the rejected input member name, taken from the request (instanceProfileName). The check's own names (sim2real-ib-nonexistent-profile-<suffix>, sim2real-ib-infra-<suffix>) are per-run values and do NOT appear in the message, so no recorded literal is part of the requirement.

Emulator source the message is produced by (citations only): services/service-com-amazonaws-imagebuilder-imagebuilder/src/ops/create_infrastructure_configuration.rs lines 339-352 raise InvalidParameterValueException with crate::state::missing_instance_profile_message(crate::state::INSTANCE_PROFILE_NAME_MEMBER); services/service-com-amazonaws-imagebuilder-imagebuilder/src/state/instance_profile.rs lines 37-63 define INSTANCE_PROFILE_NAME_MEMBER = "instanceProfileName", missing_instance_profile_message() and invalid_parameter_value_message(), which delegate to ::service_common::validation_message::parameter_value_mismatch — the shared helper that renders the "The value supplied for parameter '<member>' is not valid. <requirement>" form.

Model citation (smithy_query query="operation" operation="CreateInfrastructureConfiguration"): http PUT /CreateInfrastructureConfiguration code 200; instanceProfileName required, InstanceProfileNameType length 1..256 pattern ^[\w+=,.@-]+$; the operation's declared errors do not include InvalidParameterValueException (the service models the shape; the handler widens it in via extra_errors), and no message text is modelled.

## Steps to Reproduce
1. git_clone() the repo and boot the emulator built from it.
2. Replay the behavioral check imagebuilder.create-infrastructure-configuration-invalid-instance-profile-rejected.
3. Equivalently by hand: call imagebuilder CreateInfrastructureConfiguration (PUT /CreateInfrastructureConfiguration) with a well-formed, unique name, a fresh clientToken, and an instanceProfileName that matches ^[\w+=,.@-]+$ but names no IAM instance profile in the account/Region (so the emulator's IAM answers NoSuchEntity).
4. Observe HTTP 400 with Code InvalidParameterValueException (both correct) and body $.message = "The value supplied for parameter 'instanceProfileName' is not valid. The provided instance profile does not exist. Please specify a different instance profile and try again."
5. Expected $.message: "Invalid parameter value for instanceProfileName: The provided instance profile does not exist. Please specify a different instance profile and try again." — i.e. the prefix "Invalid parameter value for <member>: " with the member name taken from the request, then the unchanged requirement sentence.
6. Re-replay imagebuilder.create-infrastructure-configuration-invalid-instance-profile-rejected to confirm the fix (the check then also asserts the rejected name created nothing, via ListInfrastructureConfigurations filtered on name, and that a create naming a real instance profile is accepted and readable by ARN).
