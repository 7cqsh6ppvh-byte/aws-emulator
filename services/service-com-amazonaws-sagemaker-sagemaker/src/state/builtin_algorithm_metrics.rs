// SPDX-License-Identifier: CC0-1.0

//! The metric set a SageMaker BUILT-IN algorithm publishes, as the job that runs it is
//! reported with.
//!
//! # Why a built-in algorithm brings its own metric set
//!
//! `AlgorithmSpecification$MetricDefinitions` is "a list of metric definition objects. Each
//! object specifies the metric name and regular expressions used to parse algorithm logs.
//! SageMaker publishes each metric to Amazon CloudWatch", and each entry is a
//! `MetricDefinition` of a required `Name` and a required `Regex`
//! (`smithy_query(query="shape",shape="AlgorithmSpecification,MetricDefinition")`). The
//! definitions therefore belong to the ALGORITHM whose logs they parse, not to the request
//! that launches a job: a caller's own container publishes whatever metrics the caller
//! declares, while an algorithm AWS itself publishes already emits a fixed set of metrics and
//! already has the expressions that read them out of its logs. The same member's neighbour
//! says so in as many words — time-series metrics are generated without the caller asking
//! when "You use one of the SageMaker built-in algorithms"
//! (`AlgorithmSpecification$EnableSageMakerMetricsTimeSeries`).
//!
//! So a job launched from a built-in algorithm image is reported with that algorithm's own
//! metric set when its request states none, exactly as a job naming a REGISTERED algorithm is
//! reported with the set that algorithm's `TrainingSpecification` declares; a job that states
//! its own keeps exactly those, and a job running a container of the caller's own is reported
//! with none, because nothing here knows what such a container writes.
//!
//! # Which algorithm an image names, and what it publishes
//!
//! A built-in algorithm is published as an image whose repository is the algorithm's own name
//! ("Docker registry paths and example code"), so the algorithm is read off the repository the
//! image path names — through the ONE reading of which built-in algorithm a reference names
//! ([`super::built_in_algorithm_repository`]), the same reading the image's classification
//! follows from. The metric set is then that ALGORITHM's, keyed by its repository, because the
//! metrics a container emits are the container's own:
//!
//! * the gradient-boosted tree algorithm ([`super::BOOSTED_TREES_REPOSITORY`], whose artifacts
//!   this service also models — [`super::boosted_model`]) writes one line per boosting round, so
//!   its metrics are the `<channel>:<eval_metric>` pairs it publishes, read out of those lines
//!   ([`BOOSTED_TREES_METRICS`]);
//! * the linear models algorithm ([`super::LINEAR_MODELS_REPOSITORY`]) — the one built-in
//!   algorithm whose single image is trained for binary classification, multiclass
//!   classification and regression alike — writes a `#quality_metric` line per channel it
//!   evaluated and a `#progress_metric` line for the run's own progress, so its metrics are the
//!   quality metrics of each of those tasks per evaluated channel ([`LINEAR_MODELS_METRICS`]).
//!
//! Every OTHER built-in algorithm publishes metrics of its own — the clustering algorithm its
//! mean squared distance, the sequence-to-sequence algorithm its BLEU score, the object detection
//! algorithm its mean average precision — and this service carries none of those sets, so a job
//! on one of those images is reported with NO metric set rather than with another algorithm's
//! names: "a name no container emits would be a name a client could never collect a value for",
//! and a set is reported only for an algorithm whose published metrics are stated here. The same
//! holds for a container of the caller's own, whose metric names are the caller's to declare.

use super::{BOOSTED_TREES_REPOSITORY, LINEAR_MODELS_REPOSITORY};
use crate::ops::types::MetricDefinition;

/// The metric names SageMaker's built-in gradient-boosted tree algorithm publishes, and the
/// ORDER a read reports them in: recorded behaviour, which is where a built-in algorithm's
/// own set is stated at all — a `DescribeTrainingJob` of a job launched from that algorithm's
/// image carries exactly these entries. That algorithm's published metric table names the same
/// `<channel>:<metric>` metrics; neither the entries nor their order follow from the request,
/// so every job on that image is reported with this same set.
///
/// `MetricDefinitionList` is `@length 0..40`, so the whole set is reportable as it stands.
const BOOSTED_TREES_METRICS: &[&str] = &[
    "train:mae",
    "train:merror",
    "validation:mae",
    "validation:logloss",
    "validation:macro_precision",
    "train:mlogloss",
    "validation:binary_f_beta",
    "validation:recall",
    "validation:precision",
    "train:error",
    "train:ndcg",
    "validation:map",
    "validation:auc",
    "train:auc",
    "validation:error",
];

/// The expression that reads the metric `name` out of the gradient-boosted tree algorithm's
/// logs.
///
/// That algorithm writes one line per boosting round — the round in brackets, then each
/// metric as `<channel>-<metric>:<value>` behind a tab, which is the `#011` an Amazon
/// CloudWatch log line carries a tab as. So the expression anchors on the round, then on the
/// metric's own logged token, and captures the number behind it in the decimal or exponent
/// form a floating-point value is written in.
#[must_use]
fn boosted_trees_metric_regex(name: &str) -> String {
    // The logged token of a metric named `<channel>:<metric>`: the same pair, written the way
    // the container writes it into the line.
    let logged = name.replace(':', "-");
    format!(".*\\[[0-9]+\\].*#011{logged}:([-+]?[0-9]*\\.?[0-9]+(?:[eE][-+]?[0-9]+)?).*")
}

/// The gradient-boosted tree algorithm's published metric set, as every job launched from its
/// image is reported with it.
#[must_use]
fn boosted_trees_metric_definitions() -> Vec<MetricDefinition> {
    BOOSTED_TREES_METRICS
        .iter()
        .map(|name| MetricDefinition {
            name: (*name).to_string(),
            regex: boosted_trees_metric_regex(name),
        })
        .collect()
}

/// The channels the linear models algorithm's container EVALUATES the model it fits over, and so
/// publishes a quality metric per: the three channel names that algorithm documents as the data
/// it takes ("train", "validation" and "test" — `Channel$ChannelName` carries the name the
/// algorithm expects, and that algorithm's own channel table names these three).
///
/// The metric a container writes carries the channel it measured, which is why a published
/// metric name is `<channel>:<metric>`: one entry per channel per metric.
const EVALUATED_CHANNELS: &[&str] = &["train", "validation", "test"];

/// The marker a quality line carries for a metric whose value is a LOSS — the lower the
/// better.
const LOSS_VALUE: &str = "loss";

/// The marker a quality line carries for a metric whose value is a SCORE — the higher the
/// better.
const SCORE_VALUE: &str = "score";

/// The marker a quality line carries for a metric that is neither, which the container writes
/// as its own `None`.
const NO_VALUE_KIND: &str = "None";

/// The quality metrics the LINEAR MODELS algorithm publishes per evaluated channel: the
/// metric's own name, the token its container LOGS it as, and the kind of value its line
/// carries.
///
/// Recorded behaviour, which is where that algorithm's metric set is stated at all: a
/// `DescribeTrainingJob` of a job launched from its image carries one `<channel>:<metric>` entry
/// per pair below, with the expression [`linear_models_quality_regex`] builds. The set is the one
/// its single image can measure, which is why it spans three task families — that algorithm
/// trains a binary classifier, a multiclass classifier and a regressor from the same container,
/// so it publishes the binary metrics, the multiclass ones and the regression losses alike. The
/// token is the metric's own name except where the container logs it differently (the binary log
/// loss is logged as `binary_logloss`, the multiclass balanced accuracy as `balanced_accuracy`),
/// and the kind is the one the metric's value IS — a loss or an error is a loss, an accuracy, a
/// precision, a recall or a gain is a score.
///
/// Where the logged token carries a value the RUN's own configuration chooses, the published
/// expression WILDCARDS that part of it rather than naming one run's value: the F-score is logged
/// with the beta it was computed for (`binary_f_<beta>`, whose beta is the `f_beta`
/// hyperparameter's), so one expression reads that metric whatever beta the job was configured
/// with — see [`OBJECTIVE_LOGGED_TOKEN`] for the same rule on the objective's own name.
///
/// `MetricDefinitionList` is `@length 0..40`, so the whole set — these metrics across
/// [`EVALUATED_CHANNELS`], plus the three metrics of the run itself below — is reportable as it
/// stands.
const LINEAR_MODELS_METRICS: &[(&str, &str, &str)] = &[
    ("absolute_loss", "absolute_loss", LOSS_VALUE),
    ("binary_f_beta", "binary_f_\\S+", SCORE_VALUE),
    ("binary_log_loss", "binary_logloss", NO_VALUE_KIND),
    ("dcg", "dcg", SCORE_VALUE),
    ("mae", "mae", LOSS_VALUE),
    ("macro_precision", "macro_precision", SCORE_VALUE),
    ("macro_recall", "macro_recall", SCORE_VALUE),
    ("mse", "mse", LOSS_VALUE),
    ("multiclass_accuracy", "multiclass_accuracy", SCORE_VALUE),
    ("multiclass_balanced_accuracy", "balanced_accuracy", SCORE_VALUE),
    ("precision", "precision", SCORE_VALUE),
    ("recall", "recall", SCORE_VALUE),
];

/// The channel the metrics of the RUN itself are published under: the objective the fit
/// minimises and how far through the data it is are measured while the model is being fitted,
/// so they are the training channel's.
const TRAINING_CHANNEL: &str = "train";

/// The objective the fit minimises, published as a quality metric of the training channel —
/// once per pass over the data, and once more for the value the whole run ended on, which that
/// metric's own name marks as the final one.
const OBJECTIVE_LOSS_METRIC: &str = "objective_loss";

/// The objective loss of the run as a WHOLE, published beside the per-pass one.
const FINAL_OBJECTIVE_LOSS_METRIC: &str = "objective_loss:final";

/// The token the container LOGS the objective it minimises as.
///
/// The objective a fit minimises is the one the PREDICTOR being fitted has — that algorithm
/// trains a binary classifier, a multiclass classifier or a regressor from the same container,
/// each logging its own objective (`binary_classifier_objective`, `multiclass_objective`,
/// `regressor_objective`) — and which one a run fits is the run's own configuration. So the
/// published expression wildcards the part of the token that names the predictor, exactly as the
/// F-score's beta is wildcarded in [`LINEAR_MODELS_METRICS`]: one expression reads the objective
/// of whichever predictor the job fits, rather than reading one and missing the others.
const OBJECTIVE_LOGGED_TOKEN: &str = "\\S+_objective";

/// How far through its work the run is, published through that container's own progress line
/// rather than as a quality metric.
const PROGRESS_METRIC: &str = "progress";

/// The expression that reads the quality metric logged as `token` for the channel `channel`
/// out of the linear models algorithm's logs.
///
/// That container writes one quality line per measurement — the host that measured it, the
/// channel, the metric's logged token and the kind of value behind it — so the expression
/// anchors on that line and captures the value written after the kind marker.
#[must_use]
fn linear_models_quality_regex(channel: &str, token: &str, kind: &str) -> String {
    format!("#quality_metric: host=\\S+, {channel} {token} <{kind}>=(\\S+)")
}

/// The expression that reads the quality metric logged as `token` for the channel `channel` out
/// of a line that container writes for ONE PASS over the data.
///
/// A measurement taken per pass is logged with the pass it was taken on, between the host that
/// measured it and the channel it measured — so the expression that reads such a metric anchors
/// on that part of the line too, and a measurement of the run as a whole is read by
/// [`linear_models_quality_regex`], whose line carries no pass.
#[must_use]
fn linear_models_pass_quality_regex(channel: &str, token: &str, kind: &str) -> String {
    format!("#quality_metric: host=\\S+, epoch=\\S+, {channel} {token} <{kind}>=(\\S+)")
}

/// The linear models algorithm's published metric set: every quality metric of
/// [`LINEAR_MODELS_METRICS`] for every channel of [`EVALUATED_CHANNELS`], then the metrics of
/// the run itself — the objective it minimises, the value that objective ended on and its
/// progress, all three of the training channel.
#[must_use]
fn linear_models_metric_definitions() -> Vec<MetricDefinition> {
    let mut definitions: Vec<MetricDefinition> = EVALUATED_CHANNELS
        .iter()
        .flat_map(|channel| {
            LINEAR_MODELS_METRICS
                .iter()
                .map(move |(name, token, kind)| MetricDefinition {
                    name: format!("{channel}:{name}"),
                    regex: linear_models_quality_regex(channel, token, kind),
                })
        })
        .collect();
    // The objective is measured on every pass over the data, so the line the per-pass value is
    // read off carries the pass it was measured on, and the one the run's FINAL value is read
    // off — the same objective, measured once for the whole run — carries none.
    definitions.push(MetricDefinition {
        name: format!("{TRAINING_CHANNEL}:{OBJECTIVE_LOSS_METRIC}"),
        regex: linear_models_pass_quality_regex(
            TRAINING_CHANNEL,
            OBJECTIVE_LOGGED_TOKEN,
            LOSS_VALUE,
        ),
    });
    definitions.push(MetricDefinition {
        name: format!("{TRAINING_CHANNEL}:{FINAL_OBJECTIVE_LOSS_METRIC}"),
        regex: linear_models_quality_regex(TRAINING_CHANNEL, OBJECTIVE_LOGGED_TOKEN, LOSS_VALUE),
    });
    definitions.push(MetricDefinition {
        name: format!("{TRAINING_CHANNEL}:{PROGRESS_METRIC}"),
        // The progress line carries no channel and no kind: it reports the share of the work
        // the run has completed, as a percentage.
        regex: "#progress_metric: host=\\S+, completed (\\S+) %".to_string(),
    });
    definitions
}

/// The metric set the built-in algorithm the image path `image` names publishes, and `None` for
/// a path naming no built-in algorithm image, and for a built-in algorithm whose published
/// metrics this service does not carry — a caller's own container included.
///
/// Read off the ALGORITHM the image names ([`super::built_in_algorithm_repository`]), because
/// that is whose metrics they are: a reference to a REGISTERED algorithm carries its own declared
/// set (`TrainingSpecification$MetricDefinitions`), which is resolved where that reference is.
#[must_use]
pub fn builtin_image_metric_definitions(image: &str) -> Option<Vec<MetricDefinition>> {
    let algorithm = super::built_in_algorithm_repository(image)?;
    if algorithm == BOOSTED_TREES_REPOSITORY {
        return Some(boosted_trees_metric_definitions());
    }
    if algorithm == LINEAR_MODELS_REPOSITORY {
        return Some(linear_models_metric_definitions());
    }
    None
}

/// The metric set an `AlgorithmSpecification` is reported with when it states none of its own
/// and names no registered algorithm: the set of the built-in algorithm its `TrainingImage`
/// names ([`builtin_image_metric_definitions`]), and `None` for a specification that names no
/// image or names one of the caller's own containers.
#[must_use]
pub fn builtin_specification_metric_definitions(
    specification: &crate::ops::types::AlgorithmSpecification,
) -> Option<Vec<MetricDefinition>> {
    specification
        .training_image
        .as_deref()
        .and_then(builtin_image_metric_definitions)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The set a path resolves to: the gradient-boosted tree algorithm's own, the linear models
    /// algorithm's own, or none at all.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Published {
        BoostedTrees,
        LinearModels,
        Nothing,
    }

    /// RULE: the metric set follows the ALGORITHM the image names, so every entry is one of
    /// that algorithm's published metrics with the expression that reads it out of its logs,
    /// and an image naming no built-in algorithm resolves to no set.
    #[test]
    fn the_metric_set_follows_the_built_in_algorithm_the_image_names() {
        // Rows differ along what the rule generalises over: the registry the image is pulled
        // from, whether the path carries a tag, a digest or neither, which built-in algorithm
        // the repository names, and whether it names one at all.
        let rows: [(&str, &str, Published); 10] = [
            (
                "the published algorithm image of one Region",
                "433757028032.dkr.ecr.us-west-2.amazonaws.com/xgboost:1",
                Published::BoostedTrees,
            ),
            (
                "the same algorithm published in another Region, with no tag",
                "811284229777.dkr.ecr.us-east-1.amazonaws.com/xgboost",
                Published::BoostedTrees,
            ),
            (
                "the same repository pinned by digest",
                "433757028032.dkr.ecr.us-west-2.amazonaws.com/xgboost@sha256:abc",
                Published::BoostedTrees,
            ),
            (
                "the linear models algorithm's published image",
                "433757028032.dkr.ecr.us-west-2.amazonaws.com/linear-learner:1",
                Published::LinearModels,
            ),
            (
                "the same algorithm in another Region, named with no tag",
                "811284229777.dkr.ecr.us-east-1.amazonaws.com/linear-learner",
                Published::LinearModels,
            ),
            (
                "a built-in algorithm whose published metrics this service does not carry",
                "811284229777.dkr.ecr.us-east-1.amazonaws.com/kmeans:1",
                Published::Nothing,
            ),
            (
                "a framework image published beside the algorithms",
                "683313688378.dkr.ecr.us-east-1.amazonaws.com/sagemaker-xgboost:1.7-1",
                Published::Nothing,
            ),
            (
                "the same algorithm repository in the caller's own registry",
                "000000000000.dkr.ecr.us-east-1.amazonaws.com/linear-learner:1",
                Published::Nothing,
            ),
            (
                "a container of the caller's own",
                "000000000000.dkr.ecr.us-east-1.amazonaws.com/trainer:1",
                Published::Nothing,
            ),
            (
                "a repository whose name merely starts the same",
                "433757028032.dkr.ecr.us-west-2.amazonaws.com/xgboostish:1",
                Published::Nothing,
            ),
        ];
        for (case, image, published) in rows {
            let resolved = builtin_image_metric_definitions(image);
            assert_eq!(
                resolved.is_some(),
                published != Published::Nothing,
                "case {case:?}: expected the published set {published:?}, got {resolved:?}"
            );
            let Some(resolved) = resolved else {
                continue;
            };
            // Whichever set it is, every entry is carriable by the members that carry it:
            // `MetricDefinitionList` is `@length 0..40` and `MetricRegex` `@length 1..500`.
            assert!(
                resolved.len() <= 40,
                "case {case:?}: MetricDefinitionList is @length 0..40, got {}",
                resolved.len()
            );
            for entry in &resolved {
                assert!(
                    !entry.name.is_empty() && entry.name.len() <= 255,
                    "case {case:?}: MetricName is @length 1..255, got {:?}",
                    entry.name
                );
                assert!(
                    !entry.regex.is_empty() && entry.regex.len() <= 500,
                    "case {case:?}: MetricRegex is @length 1..500, got {:?}",
                    entry.regex
                );
            }
            match published {
                Published::BoostedTrees => {
                    assert_eq!(
                        resolved.len(),
                        BOOSTED_TREES_METRICS.len(),
                        "case {case:?}: one entry per metric that algorithm publishes, got \
                         {resolved:?}"
                    );
                    for (entry, name) in resolved.iter().zip(BOOSTED_TREES_METRICS) {
                        assert_eq!(
                            entry.name, *name,
                            "case {case:?}: expected the metric {name:?}, got {:?}",
                            entry.name
                        );
                        let logged = name.replace(':', "-");
                        assert!(
                            entry.regex.contains(&format!("#011{logged}:")),
                            "case {case:?}: {name:?}'s expression must read the logged token \
                             {logged:?}, got {:?}",
                            entry.regex
                        );
                    }
                }
                Published::LinearModels => {
                    assert_eq!(
                        resolved.len(),
                        EVALUATED_CHANNELS.len() * LINEAR_MODELS_METRICS.len() + 3,
                        "case {case:?}: one entry per metric that algorithm publishes per \
                         evaluated channel, beside the run's own three, got {resolved:?}"
                    );
                    // Every quality metric of every evaluated channel is there, read out of
                    // the quality line that channel's measurement is written on.
                    for channel in EVALUATED_CHANNELS {
                        for (name, token, kind) in LINEAR_MODELS_METRICS {
                            let expected = format!("{channel}:{name}");
                            let entry = resolved
                                .iter()
                                .find(|entry| entry.name == expected)
                                .unwrap_or_else(|| {
                                    panic!(
                                        "case {case:?}: expected the metric {expected:?} in \
                                         {resolved:?}"
                                    )
                                });
                            assert_eq!(
                                entry.regex,
                                linear_models_quality_regex(channel, token, kind),
                                "case {case:?}: {expected:?}'s expression must read the \
                                 quality line the container writes it on"
                            );
                        }
                    }
                    // And the run's own metrics: the objective it minimises, and its progress
                    // through the work, which that container writes on its progress line.
                    let progress = resolved
                        .iter()
                        .find(|entry| entry.name == "train:progress")
                        .unwrap_or_else(|| {
                            panic!("case {case:?}: expected train:progress in {resolved:?}")
                        });
                    assert!(
                        progress.regex.starts_with("#progress_metric: host="),
                        "case {case:?}: the progress metric is read off the progress line, \
                         got {:?}",
                        progress.regex
                    );
                    for metric in ["train:objective_loss", "train:objective_loss:final"] {
                        assert!(
                            resolved.iter().any(|entry| entry.name == metric),
                            "case {case:?}: expected {metric} in {resolved:?}"
                        );
                    }
                }
                Published::Nothing => unreachable!("an unpublished path resolves to no set"),
            }
        }
    }

    /// RULE: a metric's expression reads THAT metric's line and no other's, so no two entries
    /// of a published set share a name or an expression.
    #[test]
    fn every_published_metric_is_read_by_its_own_expression() {
        for image in [
            "433757028032.dkr.ecr.us-west-2.amazonaws.com/xgboost:1",
            "433757028032.dkr.ecr.us-west-2.amazonaws.com/linear-learner:1",
        ] {
            let resolved =
                builtin_image_metric_definitions(image).expect("a published metric set");
            let names: ::std::collections::BTreeSet<&str> =
                resolved.iter().map(|entry| entry.name.as_str()).collect();
            assert_eq!(
                names.len(),
                resolved.len(),
                "case {image:?}: every entry names a metric of its own, got {resolved:?}"
            );
            let expressions: ::std::collections::BTreeSet<&str> =
                resolved.iter().map(|entry| entry.regex.as_str()).collect();
            assert_eq!(
                expressions.len(),
                resolved.len(),
                "case {image:?}: every entry is read by an expression of its own, got \
                 {resolved:?}"
            );
        }
    }

    /// RULE: the expression captures the value the container logs, in every floating-point
    /// form it writes one in.
    #[test]
    fn the_expression_reads_the_value_the_container_logs() {
        let definitions = builtin_image_metric_definitions(
            "433757028032.dkr.ecr.us-west-2.amazonaws.com/xgboost:1",
        )
        .expect("the built-in algorithm's metric set");
        let entry = definitions
            .iter()
            .find(|entry| entry.name == "validation:auc")
            .expect("a metric of the published set");
        let expression = ::regex::Regex::new(&entry.regex).expect("a usable expression");
        // Rows differ along the form the logged value takes: a plain decimal, an integer, a
        // signed value and an exponent form.
        let rows: [(&str, &str, &str); 4] = [
            ("a decimal", "[0]#011validation-auc:0.8312", "0.8312"),
            ("an integer", "[12]#011validation-auc:1", "1"),
            ("a signed value", "[3]#011validation-auc:-0.5", "-0.5"),
            ("an exponent", "[7]#011validation-auc:1.5e-3", "1.5e-3"),
        ];
        for (case, line, expected) in rows {
            let captured = expression
                .captures(line)
                .and_then(|captures| captures.get(1))
                .map(|value| value.as_str().to_string());
            assert_eq!(
                captured.as_deref(),
                Some(expected),
                "case {case:?}: expected {expected:?} out of {line:?}, got {captured:?}"
            );
        }
        // A line of another metric is not read as this one's.
        assert!(
            expression.captures("[0]#011validation-logloss:0.2").is_none(),
            "another metric's line must not match validation:auc's expression"
        );
    }
}
