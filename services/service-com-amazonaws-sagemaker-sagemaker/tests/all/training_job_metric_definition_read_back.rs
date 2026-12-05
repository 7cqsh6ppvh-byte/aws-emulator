// SPDX-License-Identifier: CC0-1.0

//! End-to-end wire tests for the `AlgorithmSpecification.MetricDefinitions` a training job is
//! read back with.
//!
//! Every case goes over the wire (`POST /` with `X-Amz-Target: SageMaker.<Op>`, `awsJson1_1`)
//! through the same `MultiServiceRouter` the production router uses, on the harness
//! `tests/all/inference_deployment_lifecycle.rs` owns, so what these tests exercise is what a
//! real SDK client gets.
//!
//! The rules under test, each over a TABLE of inputs rather than one call:
//!
//! * `MetricDefinitions` is POSITIONAL data the caller owns: a job that states its own is read
//!   back with exactly that list, element for element at the same indices, on every read —
//!   nothing is sorted, de-duplicated, re-keyed by `Name` or replaced by a set the service
//!   resolves for itself (`MetricDefinitionList` is a Smithy list, so its order is part of its
//!   value);
//! * a job that states NONE and runs a built-in algorithm image is read back with the set that
//!   algorithm publishes, each entry carrying the expression that reads THAT metric out of the
//!   line its container writes it on — wildcarded where the logged token carries a value the
//!   run's own configuration chooses, so one expression reads the metric for every such run.

use serde_json::{json, Value};

use crate::inference_deployment_lifecycle::Emulator;
use crate::training_job_admission::training_body;
use crate::training_job_algorithm_image_detail::{image_path, specification};

/// The image path of the linear models algorithm AWS publishes, whose own metric set a job
/// stating none is read back with.
fn linear_models_image() -> String {
    format!(
        "{}:1",
        image_path("433757028032", "us-west-2", "linear-learner")
    )
}

/// Create the training job `name` with `algorithm` as its `AlgorithmSpecification`, then read it
/// back. Answers the `DescribeTrainingJob` body.
async fn create_and_describe(emulator: &Emulator, name: &str, algorithm: Value) -> Value {
    let body = training_body(name, algorithm, "s3://demo/output/");
    emulator.ok("CreateTrainingJob", &body).await;
    emulator
        .ok("DescribeTrainingJob", &json!({ "TrainingJobName": name }))
        .await
}

/// A metric set of `count` entries, laid out in the permutation `i -> (i * step) % count` of the
/// stages it names — a sequence no sort, no de-duplication and no re-keying by `Name` reproduces,
/// as long as `step` is coprime with `count`.
fn permuted_set(count: usize, step: usize) -> Value {
    let entries: Vec<Value> = (0..count)
        .map(|index| {
            let stage = (index * step) % count;
            json!({
                "Name": format!("stage{stage:02}:loss"),
                "Regex": format!("stage{stage:02} <loss>=(\\S+)"),
            })
        })
        .collect();
    Value::Array(entries)
}

/// The `Name`s of a metric set, in the order it carries them.
fn names(set: &Value) -> Vec<String> {
    set.as_array()
        .map(|entries| {
            entries
                .iter()
                .filter_map(|entry| entry.get("Name").and_then(Value::as_str))
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// RULE: `MetricDefinitions` is positional data the caller owns, so a job that states its own is
/// read back with exactly that list, element for element at the same indices — never sorted,
/// de-duplicated, re-keyed by `Name` or replaced by a set the service resolves for itself.
#[tokio::test]
async fn a_stated_metric_set_is_read_back_element_for_element() {
    // Rows differ along what the rule generalises over: how many entries the list holds (one,
    // a few, and the modelled maximum — `MetricDefinitionList` is `@length 0..40`), the order
    // they are stated in (reverse of sorted, scattered across channels, and several
    // permutations of one set of stages), whether two entries share a `Name`, and what the
    // names and expressions are made of.
    let mut rows: Vec<(String, Value)> = vec![
        (
            "one stated metric".to_string(),
            json!([{ "Name": "train:objective", "Regex": "objective=(\\S+)" }]),
        ),
        (
            "two stated metrics, stated in reverse of sorted order".to_string(),
            json!([
                { "Name": "validation:loss", "Regex": "val_loss=(\\S+)" },
                { "Name": "train:loss", "Regex": "loss=(\\S+)" },
            ]),
        ),
        (
            // The shape a client that declares a whole metric set submits: the same families
            // across three channels, in no alphabetical order at all.
            "a set scattered across three channels".to_string(),
            json!([
                { "Name": "validation:binary_log_loss", "Regex": "validation binary_logloss <None>=(\\S+)" },
                { "Name": "test:dcg", "Regex": "test dcg <score>=(\\S+)" },
                { "Name": "train:progress", "Regex": "completed (\\S+) %" },
                { "Name": "validation:mae", "Regex": "validation mae <loss>=(\\S+)" },
                { "Name": "test:binary_f_beta", "Regex": "test binary_f_\\S+ <score>=(\\S+)" },
                { "Name": "train:objective_loss", "Regex": "epoch=\\S+, train \\S+_objective <loss>=(\\S+)" },
                { "Name": "validation:multiclass_balanced_accuracy", "Regex": "validation balanced_accuracy <score>=(\\S+)" },
                { "Name": "test:mse", "Regex": "test mse <loss>=(\\S+)" },
                { "Name": "train:recall", "Regex": "train recall <score>=(\\S+)" },
                { "Name": "test:macro_f_beta", "Regex": "test macro_f_\\S+ <score>=(\\S+)" },
            ]),
        ),
        (
            // Two entries naming the SAME metric with different expressions: a list is not a
            // map, so neither is dropped and neither moves.
            "two entries sharing a Name".to_string(),
            json!([
                { "Name": "train:loss", "Regex": "first loss=(\\S+)" },
                { "Name": "other:loss", "Regex": "other=(\\S+)" },
                { "Name": "train:loss", "Regex": "second loss=(\\S+)" },
            ]),
        ),
        (
            // `MetricName` is `@pattern ^.+$`, so a name outside ASCII is a name a client may
            // state — and the expression that reads it comes back byte for byte.
            "a name and an expression outside ASCII".to_string(),
            json!([
                { "Name": "測試:損失", "Regex": "損失=(\\S+)" },
                { "Name": "träning:förlust", "Regex": "förlust=(\\S+)" },
            ]),
        ),
    ];
    // The same set of stages stated in several permutations, up to the modelled maximum: each
    // step below is coprime with its count, so each row is a different order of the same names.
    for (count, step) in [(40_usize, 17_usize), (40, 39), (13, 5), (7, 3)] {
        rows.push((
            format!("{count} stated metrics, in the permutation of step {step}"),
            permuted_set(count, step),
        ));
    }

    for (index, (case, stated)) in rows.into_iter().enumerate() {
        let emulator = Emulator::new();
        let name = format!("stated-set-{index}");
        let mut algorithm = specification(&linear_models_image());
        algorithm["MetricDefinitions"] = stated.clone();
        let described = create_and_describe(&emulator, &name, algorithm).await;

        let reported = described.pointer("/AlgorithmSpecification/MetricDefinitions");
        assert_eq!(
            reported,
            Some(&stated),
            "case {case:?}: the stated metric set must be read back element for element, got \
             {reported:?}"
        );
        // Element for element at the SAME indices, so a divergence names the index it is at.
        let reported = reported
            .and_then(Value::as_array)
            .unwrap_or_else(|| panic!("case {case:?}: expected MetricDefinitions in {described}"));
        let submitted = stated.as_array().expect("a stated list");
        assert_eq!(
            reported.len(),
            submitted.len(),
            "case {case:?}: expected {} entries, got {}",
            submitted.len(),
            reported.len()
        );
        for (at, (entry, expected)) in reported.iter().zip(submitted).enumerate() {
            assert_eq!(
                entry, expected,
                "case {case:?}: expected {expected} at index {at}, got {entry}"
            );
        }
        // The order read back is the SUBMITTED one, which for every row of more than one entry
        // is not the one a sort by `Name` would answer with — so the row would catch a
        // read-back that sorted.
        if submitted.len() > 1 {
            let mut sorted = names(&stated);
            sorted.sort();
            assert_ne!(
                sorted,
                names(&stated),
                "case {case:?}: the row must state its metrics in an order no sort reproduces, \
                 got {stated}"
            );
        }
        // A read reports, so a second read reports the same list in the same order.
        let again = emulator
            .ok("DescribeTrainingJob", &json!({ "TrainingJobName": name }))
            .await;
        assert_eq!(
            again.pointer("/AlgorithmSpecification/MetricDefinitions"),
            Some(&stated),
            "case {case:?}: a second read must report the same list, got {again}"
        );
    }
}

/// RULE: a job that states no metrics and runs a built-in algorithm image is read back with the
/// set that algorithm publishes, each entry carrying the expression that reads THAT metric out of
/// the line its container writes it on — wildcarded where the logged token carries a value the
/// run's own configuration chooses, so one expression reads the metric for every such run.
#[tokio::test]
async fn a_published_expression_reads_the_metric_whatever_the_run_configured() {
    let emulator = Emulator::new();
    let described = create_and_describe(
        &emulator,
        "published-expressions",
        specification(&linear_models_image()),
    )
    .await;
    let reported = described
        .pointer("/AlgorithmSpecification/MetricDefinitions")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("expected MetricDefinitions in {described}"))
        .clone();
    let expression_of = |metric: &str| -> ::regex::Regex {
        let entry = reported
            .iter()
            .find(|entry| entry.get("Name").and_then(Value::as_str) == Some(metric))
            .unwrap_or_else(|| panic!("expected the metric {metric:?} in {reported:?}"));
        let regex = entry
            .get("Regex")
            .and_then(Value::as_str)
            .unwrap_or_else(|| panic!("expected a Regex in {entry}"));
        ::regex::Regex::new(regex)
            .unwrap_or_else(|error| panic!("{metric:?} must be a usable expression: {error}"))
    };

    // Every published expression is one a client can run: an expression that does not compile
    // reads no metric out of any log.
    for entry in &reported {
        let metric = entry.get("Name").and_then(Value::as_str);
        let regex = entry
            .get("Regex")
            .and_then(Value::as_str)
            .unwrap_or_else(|| panic!("expected a Regex in {entry}"));
        assert!(
            ::regex::Regex::new(regex).is_ok(),
            "case {metric:?}: every published expression must be usable, got {regex:?}"
        );
    }

    // Rows differ along what the logged token carries: a token fixed for every run, one
    // carrying the beta the F-score was computed for (the `f_beta` hyperparameter's value),
    // one carrying the predictor the fit produced, and the metrics of the run itself — which
    // are read off their own line rather than a channel's quality line. The metric names and
    // log-line forms are the linear models algorithm's published ones; the balanced-accuracy
    // and per-channel objective rows are metrics the issue behind this suite did not cite.
    let rows: Vec<(&str, &str, &str, &str)> = vec![
        (
            "a token fixed for every run",
            "validation:mae",
            "#quality_metric: host=algo-1, validation mae <loss>=0.1234",
            "0.1234",
        ),
        (
            "the F-score of one beta",
            "test:binary_f_beta",
            "#quality_metric: host=algo-2, test binary_f_1.000 <score>=0.9",
            "0.9",
        ),
        (
            "the same metric of a run configured with another beta",
            "test:binary_f_beta",
            "#quality_metric: host=algo-2, test binary_f_2.5 <score>=0.42",
            "0.42",
        ),
        (
            "the multiclass balanced accuracy, logged under its own token",
            "train:multiclass_balanced_accuracy",
            "#quality_metric: host=algo-1, train balanced_accuracy <score>=0.75",
            "0.75",
        ),
        (
            "the objective of a binary classifier, measured on one pass",
            "train:objective_loss",
            "#quality_metric: host=algo-1, epoch=3, train binary_classifier_objective \
             <loss>=0.3011",
            "0.3011",
        ),
        (
            "the objective of a regressor, measured on another pass",
            "train:objective_loss",
            "#quality_metric: host=algo-1, epoch=11, train regressor_objective <loss>=1.5e-2",
            "1.5e-2",
        ),
        (
            "the objective the whole run ended on",
            "train:objective_loss:final",
            "#quality_metric: host=algo-1, train multiclass_objective <loss>=0.2",
            "0.2",
        ),
        (
            "how far through its work the run is",
            "train:progress",
            "#progress_metric: host=algo-1, completed 64.0 %",
            "64.0",
        ),
    ];
    for (case, metric, line, expected) in rows {
        let captured = expression_of(metric)
            .captures(line)
            .and_then(|captures| captures.get(1))
            .map(|value| value.as_str().to_string());
        assert_eq!(
            captured.as_deref(),
            Some(expected),
            "case {case:?}: {metric:?} must read {expected:?} out of {line:?}, got {captured:?}"
        );
    }

    // And each expression reads its OWN line and no other's: the per-pass objective is not read
    // off the line of the value the run ended on, nor that one off a per-pass line, and a
    // channel's metric is not read off another channel's line.
    let rejected: Vec<(&str, &str, &str)> = vec![
        (
            "the per-pass objective against the run's own line",
            "train:objective_loss",
            "#quality_metric: host=algo-1, train regressor_objective <loss>=0.2",
        ),
        (
            "the run's objective against a per-pass line",
            "train:objective_loss:final",
            "#quality_metric: host=algo-1, epoch=3, train regressor_objective <loss>=0.2",
        ),
        (
            "a channel's metric against another channel's line",
            "validation:mae",
            "#quality_metric: host=algo-1, test mae <loss>=0.1234",
        ),
        (
            "the F-score against another metric's line",
            "test:binary_f_beta",
            "#quality_metric: host=algo-2, test macro_precision <score>=0.9",
        ),
    ];
    for (case, metric, line) in rejected {
        assert!(
            expression_of(metric).captures(line).is_none(),
            "case {case:?}: {metric:?} must not read {line:?}"
        );
    }
}
