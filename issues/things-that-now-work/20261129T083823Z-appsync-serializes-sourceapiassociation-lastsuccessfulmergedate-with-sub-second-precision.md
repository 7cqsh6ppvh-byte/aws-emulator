Issue-Source: trace-sweep-divergence
Issue-Trace: appsync-source-association-merge-type-enum
Issue-Step: task#11
Issue-Severity: LOW
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: appsync-source-association-merge-type-enum appsync-update-association-merge-type-outside-enum
Issue-Shape-Id: com.amazonaws.appsync#AWSDeepdishControlPlaneService
Issue-Key: appsync|GetSourceApiAssociation|2xx->2xx|$.sourceApiAssociation.lastSuccessfulMergeDate
Issue-Key: appsync|UpdateSourceApiAssociation|2xx->2xx|$.sourceApiAssociation.lastSuccessfulMergeDate
Issue-Commit: b802c6764bc6a6f5bff1758d81b4d2cc0f4956e7

# AppSync serializes SourceApiAssociation lastSuccessfulMergeDate with sub-second precision

> _Note: this issue was identified against the code base at commit `b802c6764bc6a6f5bff1758d81b4d2cc0f4956e7`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetSourceApiAssociation

## Description
Every AppSync response that carries a SourceApiAssociation document serializes its SourceApiAssociation$lastSuccessfulMergeDate member as a fractional (microsecond-resolution) epoch number, which does not match the shape of the recorded AWS value for that member. The instant itself is a per-run clock value and is not asserted by the corpus; what diverges is the serialized number's shape. 2 causes in this issue; both must be closed before submitting.

AWS (common to both causes): Smithy: com.amazonaws.appsync#SourceApiAssociation$lastSuccessfulMergeDate targets com.amazonaws.appsync#Date, a plain timestamp shape with NO @timestampFormat trait, and the appsync service is restJson1 - so the protocol default (epoch-seconds) applies and the member is serialized as a JSON number of epoch seconds. Recorded behavior only for the granularity: the corpus does not assert the instant (it is a clock value), it asserts the member's shape, and the emulator's value fails that assertion. Hypothesis: AWS emits this epoch-second number at whole-second granularity, while the emulator emits a float with seven fractional digits.
Emulator (common to both causes): the handler writes the system clock straight through as a fractional epoch, so both documents carry a sub-second value (this run: 1795941313.5563352 and 1795941379.3747802 - those instants are this run's clock and are NOT the requirement; the fractional component is).
Why (common to both causes): a client that round-trips the association document, keys a cache or an idempotency check on the serialized merge date, or deserializes into a whole-second type sees a value shaped differently from AWS's, and the emulator advertises a resolution AWS does not publish, so equality against a re-read document behaves differently than against AWS.
Fix (common to both causes): the timestamp serialization for this member - project SourceApiAssociation$lastSuccessfulMergeDate to the restJson1 epoch-second granularity in the shared SourceApiAssociation response serializer (one projection, not two handlers), so both causes close together while each is replayed separately.

=== Cause 1 of 2: GetSourceApiAssociation response SourceApiAssociation$lastSuccessfulMergeDate ===
Traces: appsync-source-association-merge-type-enum#task#11 (same cluster also covers appsync-update-association-merge-type-outside-enum#task#12 and #task#14).

=== Cause 2 of 2: UpdateSourceApiAssociation response SourceApiAssociation$lastSuccessfulMergeDate ===
Traces: appsync-update-association-merge-type-outside-enum#task#13.

Related but NOT covering: the open issue 20261127T093942Z-appsync-serializes-api-and-channelnamespace-epoch-timestamps-with.md reports the same class of defect for Api$created and ChannelNamespace$created/$lastModified only; its replay keys do not name either SourceApiAssociation cluster, so these two causes are net-new and need their own replay pointer.

## Evidence
Both clusters replay 200/200 with the only divergence on the timestamp member, reported as a shape divergence against a value the corpus does not assert literally.
Cause 1 - GetSourceApiAssociation (fixture appsync-source-association-merge-type-enum, step task#11): $.sourceApiAssociation.lastSuccessfulMergeDate value_mismatch (expected '<shaped-not-asserted>', got 1795941313.5563352). Cluster members: appsync-source-association-merge-type-enum#task#11, appsync-update-association-merge-type-outside-enum#task#12, appsync-update-association-merge-type-outside-enum#task#14.
Cause 2 - UpdateSourceApiAssociation (fixture appsync-update-association-merge-type-outside-enum, step task#13): $.sourceApiAssociation.lastSuccessfulMergeDate value_mismatch (expected '<shaped-not-asserted>', got 1795941379.3747802).
Expected shape: a restJson1 epoch-second JSON number with no fractional part. Actual shape: a JSON number carrying seven fractional digits. No status or error-code divergence is involved (200 expected, 200 served).

## Steps to Reproduce
1. CreateGraphqlApi twice (a source API and a MERGED api), AssociateSourceGraphqlApi to link them, then StartSchemaMerge / let the association reach a merged state so lastSuccessfulMergeDate is populated.
2. Call GetSourceApiAssociation(mergedApiIdentifier=<merged arn>, associationId=<id>) and inspect $.sourceApiAssociation.lastSuccessfulMergeDate - it must be an epoch-second number at whole-second granularity (no fractional component), as modeled by the untraited com.amazonaws.appsync#Date timestamp under restJson1.
3. Call UpdateSourceApiAssociation on the same association and inspect $.sourceApiAssociation.lastSuccessfulMergeDate in the response - same requirement.
4. Replay appsync-source-association-merge-type-enum#task#11 and appsync-update-association-merge-type-outside-enum#task#13 to confirm both causes.
