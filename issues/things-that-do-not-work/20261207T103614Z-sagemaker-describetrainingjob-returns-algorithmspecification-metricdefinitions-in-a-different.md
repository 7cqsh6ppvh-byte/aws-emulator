Issue-Source: trace-sweep-divergence
Issue-Trace: sagemaker-training-job-hyperparameter-numeric-precision-preserved
Issue-Step: task#4
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: sagemaker-training-job-hyperparameter-numeric-precision-preserved
Issue-Shape-Id: com.amazonaws.sagemaker#SageMaker
Issue-Key: sagemaker|DescribeTrainingJob|2xx->2xx|$.AlgorithmSpecification.MetricDefinitions[*]
Issue-Commit: c6b699bc92a30417a865cb5a91fe60742db294da

# sagemaker: DescribeTrainingJob returns AlgorithmSpecification.MetricDefinitions in a different order

> _Note: this issue was identified against the code base at commit `c6b699bc92a30417a865cb5a91fe60742db294da`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeTrainingJob

## Description
1 cause.

Cause 1 of 1: DescribeTrainingJob serialises AlgorithmSpecification.MetricDefinitions in an order that does not match the order the training job carries, so the name/regex pairs land at the wrong list positions.

AWS: Smithy: AlgorithmSpecification.MetricDefinitions targets MetricDefinitionList, a `list` of MetricDefinition with @length min 0 / max 40; MetricDefinition has required members Name (MetricName, @length 1..255, @pattern ^.+$) and Regex (MetricRegex, @length 1..500, @pattern ^.+$). The member is a LIST and not a @uniqueItems set, so element order is part of the modelled wire value: DescribeTrainingJob must echo the job's metric definitions in the same sequence the job holds them in — the sequence supplied to CreateTrainingJob, or, for a built-in algorithm (the model notes time-series metrics are generated for SageMaker built-in algorithms), that algorithm's own fixed definition order. The recording shows a built-in-algorithm job whose DescribeTrainingJob response carries ~39 metric definitions in one specific order and repeats that same order on every describe. Nothing in the model licenses re-ordering the list.

Emulator: HTTP 200 with the right member present, but roughly half the list positions hold a different metric definition than the recording at the same index. At index 22 the emulator serves {Name: "validation:precision", Regex: "#quality_metric: host=\\S+, validation precision <score>=(\\S+)"} where the recorded response has {Name: "test:macro_f_beta", Regex: "#quality_metric: host=\\S+, test macro_f_\\S+ <score>=(\\S+)"}; at index 23 it serves "validation:recall" where the recording has "test:objective_loss"; at index 24 "test:absolute_loss" where the recording has "validation:binary_balanced_accuracy"; at index 26 "test:binary_log_loss" where the recording has "validation:multiclass_top_k_accuracy"; at index 27 "test:dcg" where the recording has "train:binary_classification_accuracy"; at index 29 "test:macro_precision" where the recording has "test:multiclass_top_k_accuracy". The same disagreement appears at indices 2, 3, 4, 5, 6, 8, 9, 28, 30, 33, 34, 35, 37 and 38 — 20 of the ~39 positions. Each diverging element is itself a well-formed MetricDefinition drawn from the same family of built-in metrics, so the set is broadly right and only the sequence is wrong: this is a permutation of the list, not a missing or invented entry. Nothing is said about status or error code here — both sides answer 200 with no error.

Why: MetricDefinitions is positional on the wire. A client that reads it by index — a tuning setup that points TuningObjective at "the Nth definition", a console or SDK table that lines up a metric name against the regex at the same offset, a round-trip that re-submits the described list to CreateHyperParameterTuningJob or compares it to the list it submitted — binds the wrong regex to the metric name, or fails an equality check against the definitions it just supplied. Because the list the emulator returns is a permutation, no count check and no "is this name present" check catches it; the breakage only shows up as a metric that never parses or a diff that will not reconcile. A client is also entitled to a STABLE order across describes, which an order derived from an unordered container does not give.

Hypothesis: the metric-definition table for the built-in algorithm is held in an unordered container (a hash map keyed by metric name, or a set) and the response list is built by iterating it, so the emitted sequence is whatever the container's iteration yields rather than the algorithm's declared order; the job's own CreateTrainingJob-supplied ordering is likewise not retained.

Fix: the sagemaker crate's DescribeTrainingJob response projection for AlgorithmSpecification, plus the stored training-job state it reads: keep MetricDefinitions as an ordered sequence from admission (CreateTrainingJob) through to serialisation, and define the built-in-algorithm default definitions as an ordered list so the describe projection emits them in the algorithm's own order and emits the same order on every call.

Traces: sagemaker-training-job-hyperparameter-numeric-precision-preserved#task#4 (DescribeTrainingJob, expected 200 / actual 200, body mismatch on $.AlgorithmSpecification.MetricDefinitions[2..38]).

No open issue covers this: the SageMaker training-job issues already filed (20261025T095709Z-sagemaker-training-jobs-never-run-an-accepted-createtrainingjob.md, 20261025T224154Z-sagemaker-createtrainingjob-is-accepted-but-never-executed-the.md) are about an accepted job never executing and producing no model artifact, which is job EXECUTION; this is the describe response's serialisation of a member on a job that was accepted and described successfully.

## Evidence
Fixture sagemaker-training-job-hyperparameter-numeric-precision-preserved, step task#4, operation DescribeTrainingJob, service sagemaker.

Expected status 200; actual status 200. Verdict: mismatch on response body.

Diverging JSON paths (20 of ~39 list positions): $.AlgorithmSpecification.MetricDefinitions[2], [3], [4], [5], [6], [8], [9], [22], [23], [24], [26], [27], [28], [29], [30], [33], [34], [35], [37], [38].

Representative element-level diffs reported by the replay:
- [22] expected {"Name": "test:macro_f_beta", "Regex": "#quality_metric: host=\\S+, test macro_f_\\S+ <score>=(\\S+)"}; actual {"Name": "validation:precision", "Regex": "#quality_metric: host=\\S+, validation precision <score>=(\\S+)"}
- [23] expected {"Name": "test:objective_loss", "Regex": "#quality_metric: host=\\S+, test \\S+_objective <loss>=(\\S+)"}; actual {"Name": "validation:recall", "Regex": "#quality_metric: host=\\S+, validation recall <score>=(\\S+)"}
- [24] expected {"Name": "validation:binary_balanced_accuracy", ...}; actual {"Name": "test:absolute_loss", "Regex": "#quality_metric: host=\\S+, test absolute_loss <loss>=(\\S+)"}
- [26] expected {"Name": "validation:multiclass_top_k_accuracy", ...}; actual {"Name": "test:binary_log_loss", "Regex": "#quality_metric: host=\\S+, test binary_logloss <None>=(\\S+)"}
- [27] expected {"Name": "train:binary_classification_accuracy", ...}; actual {"Name": "test:dcg", "Regex": "#quality_metric: host=\\S+, test dcg <score>=(\\S+)"}
- [29] expected {"Name": "test:multiclass_top_k_accuracy", ...}; actual {"Name": "test:macro_precision", ...}
- [30] expected {"Name": "validation:binary_classification_accuracy", ...}

The element values that appear at the wrong offsets are themselves members of the expected set, which is what identifies this as a re-ordering rather than wrong or missing content.

Model basis: com.amazonaws.sagemaker#AlgorithmSpecification$MetricDefinitions -> com.amazonaws.sagemaker#MetricDefinitionList (type list, @length 0..40, member MetricDefinition{Name required, Regex required}). No @uniqueItems, so the shape is order-bearing.

The fixture name and value counts are examples; the requirement is that the described order equal the job's stored order on every describe, not that any particular metric sit at index 22.

## Steps to Reproduce
1. Replay the wire fixture corpus against the emulator: replay_wire_corpus().
2. Take fixture sagemaker-training-job-hyperparameter-numeric-precision-preserved and run it to step task#4, which issues SageMaker.DescribeTrainingJob for the training job created earlier in the same fixture (a built-in-algorithm job).
3. Read $.AlgorithmSpecification.MetricDefinitions from the 200 response and compare it ELEMENT BY ELEMENT, by index, against the recorded response's list.
4. Observe that the member is present with the same length and broadly the same set of {Name, Regex} pairs, but ~20 positions hold a different definition than the recording — e.g. index 22 is "validation:precision" instead of "test:macro_f_beta", index 23 is "validation:recall" instead of "test:objective_loss".
5. Call DescribeTrainingJob again on the same job and compare the two emulator responses to each other to confirm whether the order is even stable between calls.
6. Pass check: the list the emulator returns equals the job's stored metric-definition sequence position for position (for a built-in algorithm, that algorithm's declared order), and is identical across repeated describes.
