Issue-Source: trace-sweep-divergence
Issue-Trace: sagemaker-training-job-hyperparameter-numeric-precision-preserved
Issue-Step: task#4
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: sagemaker-training-job-hyperparameter-numeric-precision-preserved
Issue-Shape-Id: com.amazonaws.sagemaker#SageMaker
Issue-Key: sagemaker|DescribeTrainingJob|2xx->2xx|$.AlgorithmSpecification.MetricDefinitions[*]
Issue-Commit: 2f1dfb5e69fbb08b08a0f6c09cb0cf0e6035a2be
Issue-Resolution: DECLINED — the order is already a stable property of the algorithm image; the catalogue's own membership and permutation are disclosed only by the recording, so the replay key stays still_failing (see "Resolution" below)

# sagemaker DescribeTrainingJob returns the algorithm's MetricDefinitions in an unstable order instead of the algorithm's own order

## Resolution — the one cause was DECLINED, and no handler changed

The ordering rule the report formulates ("the ORDER being a stable property of the algorithm
image named in AlgorithmSpecification (equivalently, the order CreateTrainingJob supplied when
the request carried MetricDefinitions)") is what the service already does, and the report's
hypothesis for the divergence does not hold: the published set is a static ORDERED slice per
algorithm (`src/state/builtin_algorithm_metrics.rs`), picked by the one reading of which
built-in algorithm an image path names (`src/state/built_in_algorithm_image.rs`), written onto
the stored job by the create only when the request stated no set of its own
(`src/ops/create_training_job.rs`, `materialise_job`) and replayed from that stored sequence by
the describe. No map, set or sort sits on that path, so the sequence does not differ between two
reads of one job, nor between two jobs on one algorithm's image.

What still differs from the recording is the MEMBERSHIP and the permutation of the catalogue the
algorithm's own container publishes. The model states neither: `MetricDefinitions` is a list of
`{Name, Regex}` within `@length 0..40` and says nothing about which metrics a built-in algorithm
emits or in what sequence, and the neighbouring `EnableSageMakerMetricsTimeSeries` only says such
an algorithm emits its metrics without the flag. The sequence exists in the recording alone, and
only in part: this report and the two it cites together name 26 of the recorded ~39 entries,
including metrics no rule here can derive (a per-channel objective loss, a balanced accuracy per
task family, a top-k accuracy, a macro F-score, a per-channel classification accuracy) while the
recorded total still fits inside the modelled maximum of 40 — so the recorded set is not the
cross product of the names it exposes, and neither the remaining entries nor their order follow
from anything but that one recorded response. Writing the disclosed positions in would be a table
fitted to the recorded instance and still could not reproduce the entries the recording withholds.
No refusal and no message is involved: both sides answer 200 with the member present and
well-formed.

The replay key `sagemaker|DescribeTrainingJob|2xx->2xx|$.AlgorithmSpecification.MetricDefinitions[*]`
therefore remains `still_failing`. The positional rule is now pinned by
`services/service-com-amazonaws-sagemaker-sagemaker/tests/all/training_job_published_metric_order.rs`
(`the_published_metric_sequence_keeps_its_positions_across_reads_and_jobs`), so a change that
resolves the set from an unordered container, re-sorts it at read time or lets it differ between
two reads fails the suite; which metrics each published algorithm is reported with stays pinned by
`tests/all/training_job_built_in_algorithm_image.rs` and
`tests/all/training_job_algorithm_image_detail.rs`, and a request's own list by
`tests/all/training_job_metric_definition_read_back.rs`.

> _Note: this issue was identified against the code base at commit `2f1dfb5e69fbb08b08a0f6c09cb0cf0e6035a2be`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeTrainingJob

## Description
1 cause. DescribeTrainingJob now populates AlgorithmSpecification.MetricDefinitions (the omission reported by the resolved issue 20261122T164956Z-sagemaker-describetrainingjob-read-back-omits-algorithm-metric-definitions.md is gone), but it emits the entries in a DIFFERENT ORDER than the one the algorithm image publishes. The set of {Name, Regex} pairs is right; their positions are not, and the permutation starts at index 2 and runs to the end of the list.

Cause 1 of 1: AlgorithmSpecification.MetricDefinitions is serialized in an order that does not match the algorithm's metric-definition order (fixture sagemaker-training-job-hyperparameter-numeric-precision-preserved, step task#4).
AWS: Smithy (services/service-com-amazonaws-sagemaker-sagemaker/smithy-model/com-amazonaws-sagemaker-sagemaker.json): DescribeTrainingJob input TrainingJobName required @length 1..63 @pattern ^[a-zA-Z0-9](-*[a-zA-Z0-9]){0,62}$; output DescribeTrainingJobResponse member AlgorithmSpecification -> AlgorithmSpecification; AlgorithmSpecification.MetricDefinitions -> MetricDefinitionList, which is a smithy `list` (NOT a set, no @uniqueItems) with @length 0..40, so it is an ORDERED sequence and its index positions are part of the wire value; MetricDefinition is a structure with required Name (MetricName @length 1..255 @pattern ^.+$) and required Regex (MetricRegex @length 1..500 @pattern ^.+$). The only modelled error is ResourceNotFound (client, httpError 400 [defaulted]); this step answers 200 and no error is involved. For the ORDER itself the model states nothing beyond the member being a list, so: recorded behavior only - the recording shows AWS answering a describe of a job launched from a built-in algorithm image with that algorithm's metric set in a single fixed sequence, the same sequence the algorithm publishes, so a client replaying the same job against AWS reads the same entry at the same index. The requirement is the ORDER being a stable property of the algorithm image named in AlgorithmSpecification (equivalently, the order CreateTrainingJob supplied when the request carried MetricDefinitions) - not the particular names/regexes of this corpus, which merely fill the template.
Emulator: answers 200 with the full metric set present but permuted. Replay detail (verbatim): "$.AlgorithmSpecification.MetricDefinitions[22]: missing (expected {'Name': 'test:macro_f_beta', 'Regex': '#quality_metric: host=\\S+, test macro_f_\\S+ <score>=(\\S+)'}, got {'Name': 'validation:precision', 'Regex': '#quality_metric: host=\\S+, validation precision <score>=(\\S+)'})", "$.AlgorithmSpecification.MetricDefinitions[23]: missing (expected {'Name': 'test:objective_loss', ...}, got {'Name': 'validation:recall', ...})", "$.AlgorithmSpecification.MetricDefinitions[24]: missing (expected {'Name': 'validation:binary_balanced_accuracy', ...}, got {'Name': 'test:absolute_loss', ...})", "$.AlgorithmSpecification.MetricDefinitions[26]: missing (expected {'Name': 'validation:multiclass_top_k_accuracy', ...}, got {'Name': 'test:binary_log_loss', ...})", "$.AlgorithmSpecification.MetricDefinitions[27]: missing (expected {'Name': 'train:binary_classification_accuracy', ...}, got {'Name': 'test:dcg', ...})", "$.AlgorithmSpecification.MetricDefinitions[29]: missing (expected {'Name': 'test:multiclass_top_k_accuracy', ...}, got {'Name': 'test:macro_precision', ...})" and so on; the cluster's divergence_key names indices 2,3,4,5,6,8,9,22,23,24,26,27,28,29,30,33,34,35,37,38. Every diverging position holds a WELL-FORMED MetricDefinition that belongs to the same algorithm's metric set - just the entry that belongs at another index - and indices 0,1,7 and the other unnamed positions coincide by accident of the permutation. No status divergence, no error, no missing or extra member.
Why: MetricDefinitionList is a list, so clients address it positionally. A caller that reads the describe response once (to render the job's metric table, to resolve a hyperparameter-tuning objective by position, or to diff a job's metric contract against a stored baseline) gets entries that do not line up with what AWS returns at the same index: a positional lookup silently yields the wrong metric name and the wrong scraping regex, so the wrong CloudWatch series is collected or compared. A snapshot/golden-file assertion over the response (the ordinary way a pipeline pins a job's metric contract) fails against the emulator while passing against AWS, and if the order is drawn from an unordered container it can also differ between two describes of the SAME job, which makes the response non-idempotent where AWS's is stable.
Fix: the SageMaker training-job state plus the DescribeTrainingJob output projection - specifically the step that resolves the built-in algorithm image's metric set onto the stored job and the serializer that emits AlgorithmSpecification.MetricDefinitions. The resolved set must be stored and emitted as an ORDERED sequence in the algorithm's published order (and, when CreateTrainingJob supplied MetricDefinitions, in the request's order), rather than materialized from a hash map/set or re-sorted at read time. Hypothesis: the metric catalog added for the earlier omission is keyed by metric name in an unordered map, so the emitted order is the map's iteration order.
Traces: sagemaker-training-job-hyperparameter-numeric-precision-preserved#task#4.

Related but NOT covering this cluster: 20261122T164956Z-sagemaker-describetrainingjob-read-back-omits-algorithm-metric-definitions.md and 20261115T093805Z-sagemaker-describetrainingjob-projection-drops-the-algorithm-metric-definitions.md are both RESOLVED and reported the member being ABSENT; the member is now present and the remaining fault is its order. The replay reports this cluster with owned_by [].

## Evidence
Fixture sagemaker-training-job-hyperparameter-numeric-precision-preserved, step task#4, service sagemaker, operation DescribeTrainingJob, verdict mismatch, expected status 200, actual status 200, owned_by [] (unowned), stub_path "" (not a stub).

divergence_key: service=sagemaker|DescribeTrainingJob|status=200->200|keys=$.AlgorithmSpecification.MetricDefinitions[22],$.AlgorithmSpecification.MetricDefinitions[23],$.AlgorithmSpecification.MetricDefinitions[24],$.AlgorithmSpecification.MetricDefinitions[26],$.AlgorithmSpecification.MetricDefinitions[27],$.AlgorithmSpecification.MetricDefinitions[28],$.AlgorithmSpecification.MetricDefinitions[29],$.AlgorithmSpecification.MetricDefinitions[2],$.AlgorithmSpecification.MetricDefinitions[30],$.AlgorithmSpecification.MetricDefinitions[33],$.AlgorithmSpecification.MetricDefinitions[34],$.AlgorithmSpecification.MetricDefinitions[35],$.AlgorithmSpecification.MetricDefinitions[37],$.AlgorithmSpecification.MetricDefinitions[38],$.AlgorithmSpecification.MetricDefinitions[3],$.AlgorithmSpecification.MetricDefinitions[4],$.AlgorithmSpecification.MetricDefinitions[5],$.AlgorithmSpecification.MetricDefinitions[6],$.AlgorithmSpecification.MetricDefinitions[8],$.AlgorithmSpecification.MetricDefinitions[9]

Replay detail (verbatim, as returned - the replay abridges the tail):
  $.AlgorithmSpecification.MetricDefinitions[22]: missing (expected {'Name': 'test:macro_f_beta', 'Regex': '#quality_metric: host=\\S+, test macro_f_\\S+ <score>=(\\S+)'}, got {'Name': 'validation:precision', 'Regex': '#quality_metric: host=\\S+, validation precision <score>=(\\S+)'})
  $.AlgorithmSpecification.MetricDefinitions[23]: missing (expected {'Name': 'test:objective_loss', 'Regex': '#quality_metric: host=\\S+, test \\S+_objective <loss>=(\\S+)'}, got {'Name': 'validation:recall', 'Regex': '#quality_metric: host=\\S+, validation recall <score>=(\\S+)'})
  $.AlgorithmSpecification.MetricDefinitions[24]: missing (expected {'Name': 'validation:binary_balanced_accuracy', 'Regex': '#quality_metric: host=\\S+, validation balanced_accuracy <score>=(\\S+)'}, got {'Name': 'test:absolute_loss', 'Regex': '#quality_metric: host=\\S+, test absolute_loss <loss>=(\\S+)'})
  $.AlgorithmSpecification.MetricDefinitions[26]: missing (expected {'Name': 'validation:multiclass_top_k_accuracy', 'Regex': '#quality_metric: host=\\S+, validation multiclass_top_k_accuracy_\\S+ <score>=(\\S+)'}, got {'Name': 'test:binary_log_loss', 'Regex': '#quality_metric: host=\\S+, test binary_logloss <None>=(\\S+)'})
  $.AlgorithmSpecification.MetricDefinitions[27]: missing (expected {'Name': 'train:binary_classification_accuracy', 'Regex': '#quality_metric: host=\\S+, train binary_classification_accuracy <score>=(\\S+)'}, got {'Name': 'test:dcg', 'Regex': '#quality_metric: host=\\S+, test dcg <score>=(\\S+)'})
  $.AlgorithmSpecification.MetricDefinitions[29]: missing (expected {'Name': 'test:multiclass_top_k_accuracy', 'Regex': '#quality_metric: host=\\S+, test multiclass_top_k_accuracy_\\S+ <score>=(\\S+)'}, got {'Name': 'test:macro_precision', 'Regex': '#quality_metric: host=\\S+, test macro_precision <score>=(\\S+)'})
  $.AlgorithmSpecification.MetricDefinitions[30]: missing (expected {'Name': 'validation:binary_classification_accuracy', 'Regex': '#quality_metric: host=\\S+, validation binary_classificatio[...]

Reading of the evidence: every 'got' value is a valid MetricDefinition from the SAME algorithm metric family as the 'expected' ones ({Name, Regex} pairs over the train:/validation:/test: metric names with the algorithm's '#quality_metric: host=\\S+, <metric> <loss|score>=(\\S+)' and '#progress_metric: host=\\S+, completed (\\S+) %' regex templates), so nothing is missing from the SET - the list is permuted. The diverging indices are 2-9 and 22-38; the positions not named in the key (0, 1, 7, ...) match only because the permutation happens to fix them. The metric names and regexes above are this corpus's values filling the template; the requirement is that the entry order follow the algorithm image named in AlgorithmSpecification (or the CreateTrainingJob request's order when it supplies the list), and be stable across repeated describes.

Not part of this cause: nothing. The cluster key names only MetricDefinitions indices - no timestamp or other per-run member is involved, and the status matches (200 == 200).

Smithy consulted (services/service-com-amazonaws-sagemaker-sagemaker/smithy-model/com-amazonaws-sagemaker-sagemaker.json): DescribeTrainingJob input TrainingJobName required @length 1..63 @pattern ^[a-zA-Z0-9](-*[a-zA-Z0-9]){0,62}$; output DescribeTrainingJobResponse.AlgorithmSpecification -> AlgorithmSpecification; AlgorithmSpecification.MetricDefinitions -> MetricDefinitionList = list of MetricDefinition, @length 0..40 (a list, not a set, no @uniqueItems - order is significant); MetricDefinition.Name required MetricName @length 1..255 @pattern ^.+$; MetricDefinition.Regex required MetricRegex @length 1..500 @pattern ^.+$; AlgorithmSpecification.EnableSageMakerMetricsTimeSeries documents that built-in algorithms emit their own metric set without the flag; sole modelled error ResourceNotFound (client, httpError 400 [defaulted]).

## Steps to Reproduce
1. git_clone() the repo, then run replay_wire_corpus() against the emulator built from it.
2. In the result, find the sagemaker DescribeTrainingJob cluster for fixture sagemaker-training-job-hyperparameter-numeric-precision-preserved at step task#4. It is reported verdict=mismatch with owned_by [] and stub_path "".
3. Replay that fixture and stop at step task#4 (the fixture creates a training job from a built-in algorithm image, then describes it).
4. Read $.AlgorithmSpecification.MetricDefinitions in the 200 response. Count the entries: the full metric set is present. Now compare entry-by-entry with the recorded response at the SAME indices - from index 2 onward the entries are shifted/swapped (e.g. the recording's index 22 is test:macro_f_beta while the emulator serves validation:precision there; index 27 is train:binary_classification_accuracy vs the emulator's test:dcg).
5. Confirm the set is complete and only the order diverges: no index holds a malformed or foreign MetricDefinition, and no name from the recorded set is absent from the emulator's list.
6. Call DescribeTrainingJob a second time on the same job and compare the two responses' MetricDefinitions order to each other, to see whether the order is also unstable between reads (an unordered container would make it so).
7. A fix is confirmed when sagemaker-training-job-hyperparameter-numeric-precision-preserved#task#4 replays clean - i.e. MetricDefinitions matches index-for-index - and repeated describes of one job return the same order.
