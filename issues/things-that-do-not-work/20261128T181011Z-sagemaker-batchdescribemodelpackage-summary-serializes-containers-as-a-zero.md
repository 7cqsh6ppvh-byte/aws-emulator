Issue-Source: trace-sweep-divergence
Issue-Trace: sagemaker-model-package-unicode-description-round-trip
Issue-Step: task#4
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: sagemaker-model-package-unicode-description-round-trip
Issue-Shape-Id: com.amazonaws.sagemaker#SageMaker
Issue-Key: sagemaker|BatchDescribeModelPackage|2xx->2xx|$.ModelPackageSummaries.arn:aws:sagemaker:us-west-2:000000000000:model-package/sim2real-mpg-39e95713-848c-4ed4-bae5-43a2199faa61/1.InferenceSpecification.Containers
Issue-Commit: f76c1e3c54c80f07ef7c6d95c32e1ba3149868e5

# sagemaker BatchDescribeModelPackage summary serializes Containers as a zero-length list for a package with no inference specification

> _Note: this issue was identified against the code base at commit `f76c1e3c54c80f07ef7c6d95c32e1ba3149868e5`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
BatchDescribeModelPackage

## Description
One cause (Cause 1 of 1).

Cause 1 of 1: BatchDescribeModelPackage fabricates an InferenceSpecification whose Containers list is zero-length for a model-package version that was registered WITHOUT an InferenceSpecification. Fixture sagemaker-model-package-unicode-description-round-trip, step task#4.

AWS: Smithy (services/service-com-amazonaws-sagemaker-sagemaker/smithy-model/com-amazonaws-sagemaker-sagemaker.json) — BatchDescribeModelPackage output member ModelPackageSummaries is a map of ModelPackageArn -> BatchDescribeModelPackageSummary; BatchDescribeModelPackageSummary.InferenceSpecification targets InferenceSpecification; InferenceSpecification.Containers is @required and targets ModelPackageContainerDefinitionList with @length(min: 1, max: 15). An empty list is therefore outside the modeled range, so no AWS response can serialize Containers: []. CreateModelPackage.InferenceSpecification is itself optional, and in the recording — where the package was created with a description but no inference specification — the 200 BatchDescribeModelPackage response for that ARN carries no InferenceSpecification.Containers member at all. Recorded behavior only for the choice to omit the enclosing InferenceSpecification rather than emit a degenerate one; the model supplies the min-1 constraint that makes [] unrepresentable. This cause is a success-path (200) shape divergence: no HTTP status, error code or error message differs.

Emulator: for the same ARN the emulator answers 200 but the per-ARN summary carries InferenceSpecification.Containers = []. Replay diff: `$.ModelPackageSummaries.<model-package-arn>.InferenceSpecification.Containers: unexpected_present (expected None, got [])`. The ARN, group name and version in the key are per-run values and are not part of the requirement; the requirement is that the member is ABSENT whenever the stored model-package record holds no inference specification.

Why: a client cannot distinguish "this version has no inference specification" from "this version has one". Code that branches on the presence of InferenceSpecification takes the has-one branch, and code that then reads Containers[0] — safe against AWS because the model guarantees at least one container whenever the member is present — faults or deploys nothing. A strictly validating client rejects the response outright, since Containers violates its @length min 1.

Fix: the BatchDescribeModelPackage handler's response projection/serializer for each ModelPackageSummaries map entry — construct InferenceSpecification only when the stored model-package record actually holds one, and never serialize Containers as a zero-length list. Putting the omit-when-absent rule on the stored model-package state accessor keeps the other read-backs of the same record (DescribeModelPackage, ListModelPackages) in agreement.

Related open issues that do NOT own this replay step (replay reports the cluster unowned): "sagemaker BatchDescribeModelPackage emits a degenerate empty Containers list in the per-ARN summary" (20261128T121846Z-sagemaker-batchdescribemodelpackage-emits-a-degenerate-empty-containers-list.md) and "SageMaker BatchDescribeModelPackage emits an empty InferenceSpecification.Containers list for a model package registered without one" (20261127T200716Z-sagemaker-batchdescribemodelpackage-emits-an-empty-inferencespecification-containers-list.md) both describe this fault but their Issue-Key pins an earlier run's concrete model-package ARN, so neither carries this replay key; "sagemaker read-backs diverge in shape: timestamp precision, training-job ImageMetadata, and an empty Containers list" (20261127T165701Z-sagemaker-read-backs-diverge-in-shape-timestamp-precision.md) bundles other read-back shape causes and does not carry this step either. A fixer should close this step together with those.

Traces: sagemaker-model-package-unicode-description-round-trip#task#4 (BatchDescribeModelPackage, expected 200, actual 200, body shape diverges).

## Evidence
Fixture sagemaker-model-package-unicode-description-round-trip, step task#4, operation BatchDescribeModelPackage, service sagemaker, verdict mismatch.

Expected (recorded AWS) status 200; actual status 200.

Body divergence reported by replay (generalized):
  $.ModelPackageSummaries.arn:aws:sagemaker:<region>:<account>:model-package/<group>/<version>.InferenceSpecification.Containers: unexpected_present (expected None, got [])

This run's concrete key (per-run values, NOT a requirement):
  $.ModelPackageSummaries.arn:aws:sagemaker:us-west-2:000000000000:model-package/sim2real-mpg-39e95713-848c-4ed4-bae5-43a2199faa61/1.InferenceSpecification.Containers

Expected: the summary for a model package registered without an InferenceSpecification carries no InferenceSpecification.Containers member.
Actual: InferenceSpecification.Containers is present and equal to [].

Model evidence: InferenceSpecification$Containers is @required and its target ModelPackageContainerDefinitionList carries @length(min: 1, max: 15), so [] is not a value AWS can serialize.

## Steps to Reproduce
1. Boot the emulator and point a SageMaker client at its endpoint.
2. CreateModelPackage against a versioned model package group, passing ModelPackageDescription but NO InferenceSpecification — as fixture sagemaker-model-package-unicode-description-round-trip does before task#4.
3. Call BatchDescribeModelPackage with ModelPackageArnList = [the ModelPackageArn returned in step 2].
4. Inspect the ModelPackageSummaries entry for that ARN: the emulator returns InferenceSpecification.Containers = []; AWS returns the summary with no InferenceSpecification.Containers member.
5. Equivalently: replay fixture sagemaker-model-package-unicode-description-round-trip and observe step task#4 mismatch on $.ModelPackageSummaries.<arn>.InferenceSpecification.Containers.
