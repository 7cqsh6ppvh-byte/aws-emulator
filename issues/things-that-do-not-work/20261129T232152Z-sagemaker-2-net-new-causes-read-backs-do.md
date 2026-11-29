Issue-Source: trace-sweep-divergence
Issue-Trace: sagemaker-model-package-unicode-description-round-trip
Issue-Step: task#4
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: sagemaker-model-package-unicode-description-round-trip sagemaker-training-job-hyperparameter-numeric-precision-preserved
Issue-Shape-Id: com.amazonaws.sagemaker#SageMaker
Issue-Key: sagemaker|BatchDescribeModelPackage|2xx->2xx|$.ModelPackageSummaries.arn:aws:sagemaker:us-west-2:000000000000:model-package/sim2real-mpg-c3d8c1c0-82f1-49b9-b694-ee59d80ab2a0/1.InferenceSpecification.Containers
Issue-Key: sagemaker|DescribeTrainingJob|2xx->2xx|$.AlgorithmSpecification.MetricDefinitions[*]
Issue-Key: sagemaker|DescribeTrainingJob|2xx->2xx|$.AlgorithmSpecification.MetricDefinitions[*].Regex
Issue-Commit: efad759bb5040dbc9a13f661d2266ea45eb1507c

# sagemaker: 2 net-new causes — read-backs do not echo the submitted shape: InferenceSpecification.Containers is a zero-length list and AlgorithmSpecification.MetricDefinitions is re-ordered

> _Note: this issue was identified against the code base at commit `efad759bb5040dbc9a13f661d2266ea45eb1507c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
BatchDescribeModelPackage

## Description
Two net-new divergences in SageMaker resource read-backs. In both, the response does not reproduce the shape that was registered/submitted: one synthesizes a degenerate empty collection for a member that was never supplied, the other returns a submitted list in an order other than the one submitted. Both are serialization/state-read-back defects on 200 responses, so a client sees a well-formed body whose contents do not describe its own resource.

=== Cause 1 of 2: BatchDescribeModelPackage emits InferenceSpecification.Containers as a zero-length list instead of omitting the member ===
Fixture: sagemaker-model-package-unicode-description-round-trip, step task#4 (operation BatchDescribeModelPackage, HTTP 200 both sides).

AWS: Smithy — BatchDescribeModelPackage output ModelPackageSummaries is a map of model-package ARN -> BatchDescribeModelPackageSummary; BatchDescribeModelPackageSummary.InferenceSpecification targets InferenceSpecification, whose member Containers is @required with @length(min: 1, max: 15) (target ModelPackageContainerDefinitionList). A list constrained to a minimum length of 1 can never legally be serialized as []. For a model package registered without an inference specification, the recorded AWS response does not carry the Containers member at all under that ARN's summary (recorded behavior: expected None at $.ModelPackageSummaries.<model-package-arn>.InferenceSpecification.Containers) — i.e. AWS either omits the member or omits the enclosing InferenceSpecification rather than inventing an empty container list.

Emulator: the read-back adds the member and serializes it as an empty JSON array. Replay reports, at 200/200, `$.ModelPackageSummaries.<model-package-arn>.InferenceSpecification.Containers: unexpected_present (expected None, got [])` — the ARN key in the recorded run is arn:aws:sagemaker:<region>:<account>:model-package/<model-package-group-name>/<version>, which is a per-run value, not a requirement; the requirement is that no Containers member is emitted for a package with no inference specification.

Why: a client walking ModelPackageSummaries[arn].InferenceSpecification.Containers cannot distinguish "this model package declares no inference containers" (member absent) from "it declares zero containers" (an impossible state under the @length(min: 1) constraint). Code that tests for member presence takes the present-but-empty branch and then indexes Containers[0], and a strict client or validating proxy that enforces the modeled minimum length rejects the response as malformed. Nothing a registration can do produces this value on AWS.

Fix: the BatchDescribeModelPackage handler's response projection / serializer for BatchDescribeModelPackageSummary — build InferenceSpecification from the stored model-package record and leave Containers (and InferenceSpecification itself, if it holds nothing) unset when the registration supplied none, instead of defaulting the list to empty. Never serialize a list member whose model minimum length is 1 as [].

Note on existing issues: several open issues describe this same emulator behavior in prose — 20261127T200716Z-sagemaker-batchdescribemodelpackage-emits-an-empty-inferencespecification-containers-list.md, 20261128T121846Z-sagemaker-batchdescribemodelpackage-emits-a-degenerate-empty-containers-list.md, 20261128T181011Z-sagemaker-batchdescribemodelpackage-summary-serializes-containers-as-a-zero.md, 20261128T230156Z-sagemaker-batchdescribemodelpackage-returns-inferencespecification-holding-a-zero-length.md and 20261127T165701Z-sagemaker-read-backs-diverge-in-shape-timestamp-precision.md. None of them carries this fixture step as its replay key (the replay reports this cluster as unowned), so the step below is filed here to give the fix a gate that actually re-runs it.

=== Cause 2 of 2: DescribeTrainingJob returns AlgorithmSpecification.MetricDefinitions in an order other than the one submitted to CreateTrainingJob ===
Fixture: sagemaker-training-job-hyperparameter-numeric-precision-preserved, step task#4 (operation DescribeTrainingJob, HTTP 200 both sides).

AWS: Smithy — DescribeTrainingJob output member AlgorithmSpecification targets AlgorithmSpecification, whose MetricDefinitions member targets MetricDefinitionList, a (dense, ordered) list of MetricDefinition with @length(min: 0, max: 40); MetricDefinition has @required Name and @required Regex. A Smithy list is an ordered sequence, so the value of MetricDefinitions includes its order: the describe read-back is an echo of the AlgorithmSpecification supplied to CreateTrainingJob, element for element, at the same indices.

Emulator: the list returned at the same indices holds different (Name, Regex) pairs than the ones submitted, and some submitted definitions do not appear at their submitted index at all. Replay reports, at 200/200, per-index value_mismatch and missing entries across the list, e.g. $.AlgorithmSpecification.MetricDefinitions[4].Regex, [5].Regex, [6].Regex, [10].Regex, [16].Regex, [19].Regex and whole-element divergences at [22], [23], [24], [26]-[30], [33]-[35], [37], [38] (expected element {"Name": "test:macro_f_beta", ...} at index 22, got {"Name": "validation:precision", ...}). Hypothesis: the emulator re-orders the definitions by metric Name — the served sequence runs test:* then train:* (train mae, train macro_precision, train macro_recall, ... train precision) then validation:* (validation mae, validation mse, validation precision, validation recall) in ascending name order — rather than preserving the request sequence; the model and the recording state only that the submitted order must come back.

Why: MetricDefinitions is positional data. A client that submitted its definitions in a known order and reads them back by index (to map a tuning objective onto the right regex, to re-submit a modified AlgorithmSpecification, or to diff a job against its template) gets a different regex than the one it declared, and a round-trip create -> describe -> re-create silently rewrites which regex parses which metric. A describe that is not an exact echo also breaks idempotent reconciliation: every reconcile sees a drift that does not exist.

Fix: the DescribeTrainingJob read-back path and the training-job state record — store AlgorithmSpecification.MetricDefinitions as the ordered sequence received by CreateTrainingJob and serialize it in that order; do not sort, de-duplicate, re-key by Name, or substitute a built-in metric-definition table for the submitted list.

=== Traces ===
Cause 1: sagemaker-model-package-unicode-description-round-trip#task#4 (BatchDescribeModelPackage).
Cause 2: sagemaker-training-job-hyperparameter-numeric-precision-preserved#task#4 (DescribeTrainingJob).
Smithy consulted: services/service-com-amazonaws-sagemaker-sagemaker/smithy-model/com-amazonaws-sagemaker-sagemaker.json — BatchDescribeModelPackage, BatchDescribeModelPackageSummary, InferenceSpecification (Containers @required @length 1..15), DescribeTrainingJob, AlgorithmSpecification, MetricDefinitionList (@length 0..40), MetricDefinition.

## Evidence
Cause 1 — BatchDescribeModelPackage, fixture sagemaker-model-package-unicode-description-round-trip step task#4, expected status 200, actual status 200:
  $.ModelPackageSummaries.<model-package-arn>.InferenceSpecification.Containers: unexpected_present (expected None, got [])
Expected: the member is absent for a model package registered with no inference specification. Actual: the member is present as []. Smithy constrains InferenceSpecification.Containers to @required @length(min: 1, max: 15), so [] is not a value AWS can emit. (The ARN in the recorded key — arn:aws:sagemaker:us-west-2:000000000000:model-package/<group>/<version> — is a per-run value, not part of the requirement.)

Cause 2 — DescribeTrainingJob, fixture sagemaker-training-job-hyperparameter-numeric-precision-preserved step task#4, expected status 200, actual status 200:
  $.AlgorithmSpecification.MetricDefinitions[4].Regex: expected '#quality_metric: host=\\S+, test binary_f_\\S+ <score>=(\\S+)', got '#quality_metric: host=\\S+, train mae <loss>=(\\S+)'
  $.AlgorithmSpecification.MetricDefinitions[5].Regex: expected '#quality_metric: host=\\S+, epoch=\\S+, train \\S+_objective <loss>=(\\S+)', got '#quality_metric: host=\\S+, train macro_precision <score>=(\\S+)'
  $.AlgorithmSpecification.MetricDefinitions[6].Regex: expected '#quality_metric: host=\\S+, validation balanced_accuracy <score>=(\\S+)', got '#quality_metric: host=\\S+, train macro_recall <score>=(\\S+)'
  $.AlgorithmSpecification.MetricDefinitions[10].Regex: expected '#quality_metric: host=\\S+, validation binary_f_\\S+ <score>=(\\S+)', got '#quality_metric: host=\\S+, train precision <score>=(\\S+)'
  $.AlgorithmSpecification.MetricDefinitions[16].Regex: expected '#quality_metric: host=\\S+, train \\S+_objective <loss>=(\\S+)', got '#quality_metric: host=\\S+, validation mae <loss>=(\\S+)'
  $.AlgorithmSpecification.MetricDefinitions[19].Regex: expected '#quality_metric: host=\\S+, train binary_f_\\S+ <score>=(\\S+)', got '#quality_metric: host=\\S+, validation mse <loss>=(\\S+)'
  $.AlgorithmSpecification.MetricDefinitions[22]: expected {'Name': 'test:macro_f_beta', ...}, got {'Name': 'validation:precision', ...}
  $.AlgorithmSpecification.MetricDefinitions[23]: expected {'Name': 'test:objective_loss', ...}, got {'Name': 'validation:recall', ...}
  further whole-element divergences at indices 2, 3, 4, 5, 6, 8, 9, 24, 26, 27, 28, 29, 30, 33, 34, 35, 37, 38
Expected: the exact list submitted to CreateTrainingJob, element for element, at the same indices. Actual: the same metric families served in ascending-Name order (test:* / train:* / validation:*), so each index carries a different definition than the one submitted.

## Steps to Reproduce
Cause 1:
1. Create a model package group and register a model package version WITHOUT an InferenceSpecification (the unicode-description round-trip fixture's setup).
2. Call BatchDescribeModelPackage with that model package's ARN in ModelPackageArnList.
3. Inspect ModelPackageSummaries[<arn>].InferenceSpecification: the emulator serializes Containers as [], where AWS emits no Containers member.
   Replay: fixture sagemaker-model-package-unicode-description-round-trip, step task#4.

Cause 2:
1. Call CreateTrainingJob with an AlgorithmSpecification whose MetricDefinitions list holds many (Name, Regex) pairs in a deliberately non-alphabetical order (the fixture submits ~39 test:*/train:*/validation:* definitions).
2. Call DescribeTrainingJob for that job name.
3. Compare AlgorithmSpecification.MetricDefinitions element by element with what was submitted: the emulator's list is re-ordered (ascending by Name), so indices 2..38 carry different Name/Regex pairs than the request did.
   Replay: fixture sagemaker-training-job-hyperparameter-numeric-precision-preserved, step task#4.
