Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: chime-sdk-media-pipelines.create-media-insights-pipeline-configuration-invalid-name-pattern-rejected
Issue-Shape-Id: com.amazonaws.chimesdkmediapipelines#ChimeSDKMediaPipelinesService
Issue-Key: chime-sdk-media-pipelines.create-media-insights-pipeline-configuration-invalid-name-pattern-rejected|run#14|AssertionError|assert error["Message"] == expected_message, (
Issue-Commit: f9a70fe4795ee9df41a5a3a6a5569ab8fd693e44

# chime-sdk-media-pipelines CreateMediaInsightsPipelineConfiguration: the mediaInsightsPipelineConfigurationName pattern-constraint message quotes the regex with the trailing '$' AWS does not report

> _Note: this issue was identified against the code base at commit `f9a70fe4795ee9df41a5a3a6a5569ab8fd693e44`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateMediaInsightsPipelineConfiguration

## Description
One root cause: the @pattern constraint-violation message the emulator serves for CreateMediaInsightsPipelineConfiguration's MediaInsightsPipelineConfigurationName substitutes the Smithy pattern string verbatim, including its trailing end-of-string anchor, where the real service reports that member's pattern without it. The HTTP status (400) and the error code (ValidationException) are already correct; only the `message` text diverges, by exactly one trailing character.

Cause 1 of 1: CreateMediaInsightsPipelineConfiguration, member `mediaInsightsPipelineConfigurationName`.
AWS: Smithy (services/service-com-amazonaws-chimesdkmediapipelines-chimesdkmediapipelinesservice/smithy-model/com-amazonaws-chimesdkmediapipelines-chimesdkmediapipelinesservice.json): CreateMediaInsightsPipelineConfiguration.MediaInsightsPipelineConfigurationName -> MediaInsightsPipelineConfigurationNameString, @required, @length min 2/max 64, @pattern "^[0-9a-zA-Z._-]+$"; the operation models BadRequestException at httpError 400 and is bound to POST /media-insights-pipeline-configurations. Recorded behavior: a name containing a character outside that class (e.g. '@') is refused with HTTP 400, error code ValidationException, and the message template `1 validation error detected: Value '<value>' at 'mediaInsightsPipelineConfigurationName' failed to satisfy constraint: Member must satisfy regular expression pattern: ^[0-9a-zA-Z._-]+`. Fixed text of that template: "1 validation error detected: Value '", "' at '", "' failed to satisfy constraint: Member must satisfy regular expression pattern: ". Variable parts: `<value>` is the rejected name taken verbatim from the request, `mediaInsightsPipelineConfigurationName` is the member name, and the trailing regex is the pattern text the service reports for that member — for this member AWS reports it with the leading `^` present and the trailing `$` ABSENT. (AWS's reported pattern text is per-member and is not derivable by one normalization rule: the sibling Arn member of StartSpeakerSearchTask is reported WITH both anchors, and GuidString members are reported with NEITHER. It must be treated as the member's reported pattern string, not as the emulator's compiled regex re-serialized.)
Emulator: returns the correct HTTP 400 / ValidationException and the correct value and member-name substitutions, but renders the pattern slot as `^[0-9a-zA-Z._-]+$` — one spurious trailing `$` versus AWS's `^[0-9a-zA-Z._-]+`. Replay output: expected message "... Member must satisfy regular expression pattern: ^[0-9a-zA-Z._-]+", got "... Member must satisfy regular expression pattern: ^[0-9a-zA-Z._-]+$". The rest of the check passes: the rejected name does not appear in ListMediaInsightsPipelineConfigurations, and the positive control with a valid name is created and keeps its name.
Why: the error message is a requirement of the error response. A client that asserts on, logs, or surfaces the constraint text sees a pattern string the real service never emits, and any client-side validator or test that re-derives the accepted name grammar from the reported pattern derives a different (fully anchored) expression than AWS reports. Message-matching clients and golden-output tests fail against the emulator on a name-validation path every caller hits.
Fix: the shared @pattern constraint-violation message rendering used by this service's request validation for CreateMediaInsightsPipelineConfiguration — the `<pattern>` slot must be filled with the pattern text the service reports for that member, not with the modelled regex re-serialized.
Traces: behavioral check chime-sdk-media-pipelines.create-media-insights-pipeline-configuration-invalid-name-pattern-rejected.

Relation to open issues: the open issue 20261127T195730Z-chime-sdk-media-pipelines-pattern-constraint-validation-messages.md covers the same message-rendering path but for DeleteMediaPipeline/StartSpeakerSearchTask/StopSpeakerSearchTask (its Issue-Keys name only those three operations) and describes the OPPOSITE substitution error there (a trailing `$` being stripped where AWS keeps it, plus a spurious leading `^`). It does not carry this operation or this member, so this check is not covered by it; a fix must make the pattern slot per-member faithful rather than apply any single global anchor rule. The fixed issue 20261128T224726Z-chime-sdk-media-pipelines-2-net-new-root--r2.md addressed GuidString pattern-constraint messages only, which is a different member and a different reported form.

## Evidence
Behavioral replay of suite simparity-behavioral-aws-v1 against the emulator built from this checkout: 25/30 passed; the only failure not already owned by an open issue is

[mismatch] chime-sdk-media-pipelines.create-media-insights-pipeline-configuration-invalid-name-pattern-rejected
  AssertionError raised at check line 58 (assert error["Message"] == expected_message):
  expected: "1 validation error detected: Value '<rejected-name>' at 'mediaInsightsPipelineConfigurationName' failed to satisfy constraint: Member must satisfy regular expression pattern: ^[0-9a-zA-Z._-]+"
  actual:   "1 validation error detected: Value '<rejected-name>' at 'mediaInsightsPipelineConfigurationName' failed to satisfy constraint: Member must satisfy regular expression pattern: ^[0-9a-zA-Z._-]+$"
  delta: a spurious trailing '$' in the reported regular-expression pattern. Everything else matches: error["Code"] == "ValidationException" passes, and the rejected name is correctly absent from ListMediaInsightsPipelineConfigurations.

The concrete rejected name in the run ('sim2real-invalid@name-suffix<random>') is a per-run value generated by the check's unique_name helper; it fills the template's <value> slot and is not part of the requirement. The requirement is that the <value> slot is filled from the request and that the pattern slot reads exactly `^[0-9a-zA-Z._-]+`.

Model grounding: MediaInsightsPipelineConfigurationNameString @length 2..64, @pattern "^[0-9a-zA-Z._-]+$"; CreateMediaInsightsPipelineConfiguration errors include BadRequestException (client, httpError 400).

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the behavioral suite simparity-behavioral-aws-v1.
2. Create an IAM role trusted by mediapipelines.chime.amazonaws.com and an ACTIVE Kinesis data stream to use as a KinesisDataStreamSink InsightsTarget.
3. Positive control: POST /media-insights-pipeline-configurations with a valid MediaInsightsPipelineConfigurationName (only [0-9a-zA-Z._-], 2..64 chars), that ResourceAccessRoleArn, and Elements = [AmazonTranscribeProcessor, KinesisDataStreamSink]. It succeeds and persists the requested name.
4. Repeat the same request with MediaInsightsPipelineConfigurationName containing a character outside the class, e.g. 'sim2real-invalid@name-x'.
5. Observe HTTP 400 with Code ValidationException (correct) and compare the Message against AWS's: it must end with "Member must satisfy regular expression pattern: ^[0-9a-zA-Z._-]+"; the emulator appends a trailing '$'.
6. Re-replay check chime-sdk-media-pipelines.create-media-insights-pipeline-configuration-invalid-name-pattern-rejected to confirm the fix.
