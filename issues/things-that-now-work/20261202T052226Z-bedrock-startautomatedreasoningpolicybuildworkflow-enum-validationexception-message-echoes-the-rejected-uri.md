Issue-Source: trace-sweep-divergence
Issue-Trace: automated-reasoning-policy-workflow-start-refusals
Issue-Step: task#4
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: automated-reasoning-policy-workflow-start-refusals
Issue-Shape-Id: com.amazonaws.bedrock#AmazonBedrockControlPlaneService
Issue-Key: bedrock|StartAutomatedReasoningPolicyBuildWorkflow|4xx->4xx|$.message
Issue-Commit: 44f7ffa109b2305cc9c7f7b6dc3f3e98b6a0a525

# StartAutomatedReasoningPolicyBuildWorkflow enum ValidationException message echoes the rejected URI label and advertises an incomplete value set

> _Note: this issue was identified against the code base at commit `44f7ffa109b2305cc9c7f7b6dc3f3e98b6a0a525`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
StartAutomatedReasoningPolicyBuildWorkflow

## Description
One root cause in the bedrock control plane: the generated "1 validation error detected: ..." sentence produced when the buildWorkflowType URI label is not a modeled enum value diverges from AWS's in two independent ways — it interpolates the rejected value that AWS withholds for @httpLabel members, and the enum value set it renders is missing one accepted value. The HTTP status (400) and the error code are already correct; only $.message diverges. Number of causes to close: 1.

Related open issue: 20261127T202739Z-bedrock-control-plane-refusal-messages-are-emulator-authored.md describes a message family of the same shape (its prose mentions a buildWorkflowType cause), but the replay does NOT mark this cluster owned — that issue's replay keys cover bedrock|StartAutomatedReasoningPolicyTestWorkflow|4xx->4xx|$.message, bedrock|CancelAutomatedReasoningPolicyBuildWorkflow|4xx->4xx|$.message and bedrock|GetAdvancedPromptOptimizationJob|4xx->4xx|$.message, and NOT bedrock|StartAutomatedReasoningPolicyBuildWorkflow|status=400->400|keys=$.message. This cluster is therefore still ungated and is filed here so a fixer re-replays it.

Cause 1 of 1: the buildWorkflowType enum ValidationException message echoes the offending label value and prints an incomplete enum value set.
AWS: Smithy (com.amazonaws.bedrock) StartAutomatedReasoningPolicyBuildWorkflow — POST /automated-reasoning-policies/{policyArn}/build-workflows/{buildWorkflowType}/start; buildWorkflowType is a required @httpLabel member targeting the enum AutomatedReasoningPolicyBuildWorkflowType; ValidationException is modeled with httpError 400. Recorded behavior: an unmodeled workflow-type label is refused 400 with the message "1 validation error detected: Value at '<member name>' failed to satisfy constraint: Member must satisfy enum value set: [<the service's accepted values>]". The FIXED text is "1 validation error detected: Value at '" + member name + "' failed to satisfy constraint: Member must satisfy enum value set: [" + values + "]". The variable parts are the member name taken from the request binding (buildWorkflowType) and the service's enum value set — and NOT the caller-supplied value, which AWS omits for a member bound to the URI path. The recorded value set is [GENERATE_POLICY_SCENARIOS, GENERATE_FIDELITY_REPORT, REFINE_POLICY, IMPORT_POLICY, RESOLVE_POLICY_AMBIGUITIES, BUILD_FIXED_SCHEMA_POLICY, INGEST_CONTENT, ITERATIVELY_REFINE_POLICY] — eight values, including BUILD_FIXED_SCHEMA_POLICY, which the on-disk model's enum (INGEST_CONTENT, REFINE_POLICY, IMPORT_POLICY, GENERATE_FIDELITY_REPORT, GENERATE_POLICY_SCENARIOS, RESOLVE_POLICY_AMBIGUITIES, ITERATIVELY_REFINE_POLICY) omits. Hypothesis: AWS suppresses the offending value for URI-path-bound members, and the live service's enum is a superset of the checked-in model's. The recording does not constrain the ORDER in which the values are listed.
Emulator: 400 with the error code correct, but the message "1 validation error detected: Value '<the rejected label>' at 'buildWorkflowType' failed to satisfy constraint: Member must satisfy enum value set: [INGEST_CONTENT, REFINE_POLICY, IMPORT_POLICY, GENERATE_FIDELITY_REPORT, GENERATE_POLICY_SCENARIOS, RESOLVE_POLICY_AMBIGUITIES, ITERATIVELY_REFINE_POLICY]" — it inserts "Value '<value>' at" where AWS writes "Value at", and it advertises seven of the eight values AWS accepts.
Why: the value set in this sentence is how a client discovers what the service accepts, so a caller reading the emulator's message concludes BUILD_FIXED_SCHEMA_POLICY is not a valid workflow type and never attempts a workflow AWS supports. The spurious value echo also makes the sentence unmatchable for client branching, test assertions and log scrapers written against AWS's constant text, and it reflects a caller-supplied URI segment back into the error body, which AWS deliberately avoids for these members.
Fix: the request-validation message builder for @httpLabel members on this service's refusal path (suppress the value segment for URI-bound members) and the buildWorkflowType enum value set it renders for StartAutomatedReasoningPolicyBuildWorkflow.
Traces: automated-reasoning-policy-workflow-start-refusals#task#4

## Evidence
Wire-replay mismatch from simparity-wire-aws-v1 (trace_set_id simparity-wire-aws-v1, divergence_key bedrock|StartAutomatedReasoningPolicyBuildWorkflow|status=400->400|keys=$.message). Status matched (400 expected, 400 actual) and the error code matched; only $.message diverged. The label value below is this run's value filling the template, not part of the requirement.

automated-reasoning-policy-workflow-start-refusals#task#4 — StartAutomatedReasoningPolicyBuildWorkflow with an unmodeled buildWorkflowType URI label:
  Expected 400 message: "1 validation error detected: Value at 'buildWorkflowType' failed to satisfy constraint: Member must satisfy enum value set: [GENERATE_POLICY_SCENARIOS, GENERATE_FIDELITY_REPORT, REFINE_POLICY, IMPORT_POLICY, RESOLVE_POLICY_AMBIGUITIES, BUILD_FIXED_SCHEMA_POLICY, INGEST_CONTENT, ITERATIVELY_REFINE_POLICY]"
  Actual   400 message: "1 validation error detected: Value 'SUMMARIZE_CONTENT' at 'buildWorkflowType' failed to satisfy constraint: Member must satisfy enum value set: [INGEST_CONTENT, REFINE_POLICY, IMPORT_POLICY, GENERATE_FIDELITY_REPORT, GENERATE_POLICY_SCENARIOS, RESOLVE_POLICY_AMBIGUITIES, ITERATIVELY_REFINE_POLICY]"

Two diffs, both part of the single message-construction cause:
  1. The rejected value ('SUMMARIZE_CONTENT' in this run — a request value) must NOT appear: AWS writes "Value at 'buildWorkflowType'", the emulator writes "Value 'SUMMARIZE_CONTENT' at 'buildWorkflowType'".
  2. BUILD_FIXED_SCHEMA_POLICY is absent from the advertised value set. smithy_query on the on-disk model confirms AutomatedReasoningPolicyBuildWorkflowType lists only the seven values the emulator prints, so the emulator is faithfully rendering a model enum that is a strict subset of what the service accepts.

Model references used: smithy_query query=operation StartAutomatedReasoningPolicyBuildWorkflow — buildWorkflowType {httpLabel: true, required: true, target AutomatedReasoningPolicyBuildWorkflowType, type enum}, ValidationException errorKind client httpError 400, http POST /automated-reasoning-policies/{policyArn}/build-workflows/{buildWorkflowType}/start; smithy_query query=shape AutomatedReasoningPolicyBuildWorkflowType — values [INGEST_CONTENT, REFINE_POLICY, IMPORT_POLICY, GENERATE_FIDELITY_REPORT, GENERATE_POLICY_SCENARIOS, RESOLVE_POLICY_AMBIGUITIES, ITERATIVELY_REFINE_POLICY].

## Steps to Reproduce
Replay wire fixture step automated-reasoning-policy-workflow-start-refusals#task#4 of simparity-wire-aws-v1 against the emulator's bedrock control plane and compare the error message body only (status 400 and the error code already match):

1. POST /automated-reasoning-policies/{policyArn}/build-workflows/{buildWorkflowType}/start with a buildWorkflowType URI label that is not a modeled enum value (the fixture uses SUMMARIZE_CONTENT), a well-formed policyArn and a valid sourceContent payload.
2. Expect 400 ValidationException with message "1 validation error detected: Value at 'buildWorkflowType' failed to satisfy constraint: Member must satisfy enum value set: [GENERATE_POLICY_SCENARIOS, GENERATE_FIDELITY_REPORT, REFINE_POLICY, IMPORT_POLICY, RESOLVE_POLICY_AMBIGUITIES, BUILD_FIXED_SCHEMA_POLICY, INGEST_CONTENT, ITERATIVELY_REFINE_POLICY]".
3. Assert the sentence contains NO rejected value (no "Value '<...>' at" segment) and that the advertised value set includes BUILD_FIXED_SCHEMA_POLICY alongside the seven values currently in the model's enum.
