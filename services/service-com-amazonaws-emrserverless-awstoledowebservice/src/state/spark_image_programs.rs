// SPDX-License-Identifier: CC0-1.0

//! The programs the IMAGE a job run executes on ships, and how a Spark submit names one.
//!
//! `SparkSubmit$entryPoint` is "The entry point for the Spark submit job run", which is any
//! entry point `spark-submit` takes — including a file that is ALREADY ON THE IMAGE the run
//! executes on, which `spark-submit` names with the `local://` scheme ("a URI ... as a path
//! on each worker node"). The Amazon EMR image ships the Apache Spark examples under
//! `/usr/lib/spark/examples`: the `org.apache.spark.examples` classes in its examples JAR,
//! and the same examples' own Python form beside them. A submit of one of those — the
//! documented smoke test of an Amazon EMR Serverless application — names a program the
//! ENVIRONMENT holds rather than one the caller uploaded, so there is nothing to download
//! and nothing of the caller's to run: the program is part of the image.
//!
//! This module is that part of the image. Each entry carries the example's own program, and
//! a run of it is a real run: the program is executed by the same contained interpreter and
//! the same in-process Spark runtime every submitted application runs through
//! ([`super::spark_job_run`]), so what the run comes to rest in is what the example's own
//! computation came to — the estimate it computed, or the exception its own arguments made
//! it raise. Nothing is read off the submit and no outcome is synthesised.
//!
//! The image ships each example in two forms, a JVM class in the examples JAR and the same
//! program in Python beside it, and this emulator embeds no Java virtual machine: the form
//! it holds is the Python one, which is why one entry answers for the example's Scala and
//! Java classes and for the example file itself. An image path this module holds nothing
//! for is answered by saying so ([`IMAGE_PROGRAM_UNKNOWN`]) rather than by an outcome
//! nothing produced.
//!
//! # What an argument of the submit can reach
//!
//! A program here is given the submit's own `entryPointArguments` on its command line, so
//! what those arguments can reach is this module's business. Two things bound it, and
//! neither is this module's to relax:
//!
//! * WHAT it may read. The program's filesystem is the one
//!   [`::service_common::spark_runtime`] gives every submitted program: a path in Amazon S3
//!   is an object of this emulator's own object store, reached with the SDK the runtime
//!   supplies the guest and signed as the identity the run executes as, and a path in any
//!   other filesystem is one this emulator holds nothing for and is answered the way Hadoop
//!   answers an unknown one. No host path is reachable from it: the interpreter registers
//!   none of the native modules that open a host file ([`super::spark_job_run`] states which
//!   engine runs these programs and under what containment), so an argument naming one
//!   fails the program rather than reading this machine.
//! * HOW MUCH it may spend. The run is given the step, memory, scratch, recursion and
//!   output ceilings of [`super::spark_job_run::workload_budget`], the span of its own time
//!   [`super::spark_job_run::WORKLOAD_RUN_CEILING`] bounds and the host time
//!   [`super::spark_job_run::WORKLOAD_HOST_CEILING`] bounds, and a run stopped at any of
//!   them reports the modelled failure state saying which. Beside that, a program here whose
//!   WORK is sized by an argument holds that size to what this image's own worker runs
//!   ([`MAX_EXAMPLE_PARTITIONS`]), so one submit cannot ask this process for unbounded work
//!   in the first place.

/// The URI scheme `spark-submit` names a file already on the image with.
pub const IMAGE_URI_SCHEME: &str = "local://";

/// The file name of the JAR the image ships the Spark examples in.
///
/// Matched on the file NAME rather than on a whole path, because an image ships the JAR
/// under its plain name and under the release-stamped name of the same artifact
/// (`spark-examples_<scala>-<version>.jar`), both in the examples directory.
const SPARK_EXAMPLES_JAR_PREFIX: &str = "spark-examples";

/// The extension of a JAR, which is the form a JVM program is submitted in.
pub const JAR_EXTENSION: &str = ".jar";

/// One program the image ships for submission.
#[derive(Debug, Clone, Copy)]
pub struct ImageProgram {
    /// The main classes of the examples JAR that run this program: the Scala and the Java
    /// form of ONE example are one program, so a submit of either names this entry.
    pub main_classes: &'static [&'static str],
    /// The file the image holds the program itself as, which is also the path a run of it
    /// reports its own frames from, and an entry point may name it directly.
    pub path: &'static str,
    /// The program's own source, as the image ships it, before the bounds this image holds
    /// an example to are rendered into it ([`ImageProgram::source`]).
    template: &'static str,
}

impl ImageProgram {
    /// Whether `main_class` names this program.
    fn runs(&self, main_class: &str) -> bool {
        self.main_classes.contains(&main_class)
    }

    /// The program as this image RUNS it: its own source, with the bound this image holds
    /// the work of an example to rendered in ([`MAX_EXAMPLE_PARTITIONS`]).
    #[must_use]
    pub fn source(&self) -> String {
        self.template
            .replace("@@MAX_PARTITIONS@@", &MAX_EXAMPLE_PARTITIONS.to_string())
    }
}

/// Every program this image ships for submission.
///
/// SOURCE: the Apache Spark examples an Amazon EMR image ships under
/// `/usr/lib/spark/examples` — the `org.apache.spark.examples` classes of its examples JAR,
/// and the same examples' Python form under `examples/src/main/python`. Each entry's program
/// is that example's own: what it computes, what it prints and what it raises are the
/// example's, not this emulator's.
pub const IMAGE_PROGRAMS: &[ImageProgram] = &[
    ImageProgram {
        main_classes: &[
            "org.apache.spark.examples.SparkPi",
            "org.apache.spark.examples.JavaSparkPi",
        ],
        path: "/usr/lib/spark/examples/src/main/python/pi.py",
        template: SPARK_PI_SOURCE,
    },
];

/// How many partitions an example of this image runs over at most, whatever its argument
/// asks for.
///
/// CHOSEN, and this image's own: the worker these examples run on is THIS process, so the
/// work one submit can ask of it is held here rather than following the argument. The
/// example's own sample count is a hundred thousand points per partition, and this is the
/// count that keeps one run's work inside the step budget every submitted program is given
/// ([`super::spark_job_run::MAX_WORKLOAD_STEPS`]) — which is also the example's own default
/// partition count, so a submit that names none runs exactly what the example does. A submit
/// asking for more partitions gets this many, and the estimate the program prints is the
/// estimate over the points it really drew.
pub const MAX_EXAMPLE_PARTITIONS: i64 = 2;

/// `JobRun$stateDetails` of a run whose entry point names a file ON THE IMAGE that this
/// image holds no program at.
///
/// It names no path: `SparkSubmit$entryPoint` and `SparkSubmit$sparkSubmitParameters` are
/// both `@sensitive`, so neither the path nor the main class the submit carried is written
/// into a state detail this service also publishes into the run's log artifacts.
pub const IMAGE_PROGRAM_UNKNOWN: &str =
    "this image holds no program at the entry point's own path.";

/// The same, for a JAR on the image submitted without the main class to run in it.
pub const IMAGE_MAIN_CLASS_MISSING: &str =
    "a JAR entry point runs the main class its Spark submit parameters name, and this \
     submit names none.";

/// The same, for a JAR on the image whose main class is not one this image runs.
pub const IMAGE_MAIN_CLASS_UNKNOWN: &str =
    "the main class this Spark submit names is not one this image runs.";

/// What an entry point naming a file on the image resolved to.
#[derive(Debug, Clone)]
pub enum ImageEntryPoint {
    /// The program the image holds for it, which the run EXECUTES.
    Program(&'static ImageProgram),
    /// The entry point names a file on the image that this image holds no program for, and
    /// this is what the run's `stateDetails` says about it.
    Unknown(&'static str),
}

/// The program the image holds for `entry_point`, or `None` when the entry point names no
/// file on the image at all (an object in Amazon S3, say — which is read rather than held
/// here).
///
/// A JAR on the image runs the main class its `sparkSubmitParameters` name, exactly as
/// `spark-submit` does; a file the image ships the program itself as is named directly and
/// needs no class.
pub fn image_entry_point(
    entry_point: &str,
    spark_submit_parameters: Option<&str>,
) -> Option<ImageEntryPoint> {
    let path = entry_point.trim().strip_prefix(IMAGE_URI_SCHEME)?;
    let path = path.trim();
    if let Some(program) = IMAGE_PROGRAMS.iter().find(|program| program.path == path) {
        return Some(ImageEntryPoint::Program(program));
    }
    if !names_the_examples_jar(path) {
        return Some(ImageEntryPoint::Unknown(IMAGE_PROGRAM_UNKNOWN));
    }
    let Some(main_class) = main_class_of(spark_submit_parameters) else {
        return Some(ImageEntryPoint::Unknown(IMAGE_MAIN_CLASS_MISSING));
    };
    match IMAGE_PROGRAMS
        .iter()
        .find(|program| program.runs(&main_class))
    {
        Some(program) => Some(ImageEntryPoint::Program(program)),
        None => Some(ImageEntryPoint::Unknown(IMAGE_MAIN_CLASS_UNKNOWN)),
    }
}

/// Whether `path` names the examples JAR of the image.
fn names_the_examples_jar(path: &str) -> bool {
    let file_name = path.rsplit('/').next().unwrap_or(path);
    file_name.starts_with(SPARK_EXAMPLES_JAR_PREFIX) && file_name.ends_with(JAR_EXTENSION)
}

/// The main class a Spark submit's parameters name, as `spark-submit` reads it: the value of
/// `--class`, given as the next argument or joined to it by `=`.
pub fn main_class_of(spark_submit_parameters: Option<&str>) -> Option<String> {
    let parameters = spark_submit_parameters?;
    let mut tokens = parameters.split_whitespace();
    while let Some(token) = tokens.next() {
        if let Some(joined) = token.strip_prefix("--class=") {
            if !joined.is_empty() {
                return Some(joined.to_string());
            }
            continue;
        }
        if token == "--class" {
            let named = tokens.next()?;
            if !named.is_empty() {
                return Some(named.to_string());
            }
            return None;
        }
    }
    None
}

/// `SparkPi` / `JavaSparkPi`, as the image ships the example: it estimates pi by sampling
/// points of the unit square on as many partitions as its argument asks for, and prints the
/// estimate it computed.
///
/// The sampling and the arithmetic are the example's own — one hundred thousand samples per
/// partition, over the half-open range the example parallelises, with the estimate taken
/// over the samples it drew. The PARTITION COUNT is held to what this image's own worker
/// runs ([`MAX_EXAMPLE_PARTITIONS`], rendered in by [`ImageProgram::source`]), so the work
/// one submit asks of this process is bounded by the image rather than by the argument; the
/// estimate stays the estimate over the points really drawn.
const SPARK_PI_SOURCE: &str = r#"
"""Estimates pi by sampling points of the unit square."""

import sys
from operator import add
from random import random

from pyspark.sql import SparkSession

# The partitions this image's worker runs an example over, at most.
MAX_PARTITIONS = @@MAX_PARTITIONS@@

spark = SparkSession.builder.appName("Spark Pi").getOrCreate()
asked = int(sys.argv[1]) if len(sys.argv) > 1 else 2
slices = max(min(asked, MAX_PARTITIONS), 1)
# The example's own sample count: 100 000 points per partition.
n = 100000 * slices


def inside_the_circle(_):
    x = random() * 2 - 1
    y = random() * 2 - 1
    return 1 if x * x + y * y <= 1 else 0


count = spark.sparkContext.parallelize(range(1, n), slices).map(inside_the_circle).reduce(add)
print("Pi is roughly %f" % (4.0 * count / (n - 1)))
spark.stop()
"#;

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: an entry point naming a file on the image resolves to the program the image
    /// holds for it — a JAR to the main class its parameters name, an example file to
    /// itself — and an entry point naming no file on the image resolves to nothing here.
    #[test]
    fn an_image_entry_point_resolves_to_the_program_the_image_holds() {
        // (case, the entry point, the submit's parameters, the path of the program it runs)
        let rows: Vec<(&str, &str, Option<&str>, Option<&str>)> = vec![
            (
                "the examples JAR with a Scala example's class",
                "local:///usr/lib/spark/examples/jars/spark-examples.jar",
                Some("--class org.apache.spark.examples.SparkPi --conf spark.executor.cores=1"),
                Some("/usr/lib/spark/examples/src/main/python/pi.py"),
            ),
            (
                "the release-stamped examples JAR with a Java example's class",
                "local:///usr/lib/spark/examples/jars/spark-examples_2.12-3.5.4-amzn-0.jar",
                Some("--class=org.apache.spark.examples.JavaSparkPi"),
                Some("/usr/lib/spark/examples/src/main/python/pi.py"),
            ),
            (
                "the examples JAR with the other form of the same example's class",
                "local:///usr/lib/spark/examples/jars/spark-examples.jar",
                Some("--class org.apache.spark.examples.JavaSparkPi s3://bucket/unused"),
                Some("/usr/lib/spark/examples/src/main/python/pi.py"),
            ),
            (
                "an example file of the image named directly",
                "local:///usr/lib/spark/examples/src/main/python/pi.py",
                None,
                Some("/usr/lib/spark/examples/src/main/python/pi.py"),
            ),
            (
                "an object in Amazon S3, which is no file of the image",
                "s3://bucket/code/app.py",
                None,
                None,
            ),
            (
                "a JAR in Amazon S3 naming a class",
                "s3://bucket/code/app.jar",
                Some("--class com.example.Main"),
                None,
            ),
        ];
        for (case, entry_point, parameters, expected) in rows {
            let resolved = image_entry_point(entry_point, parameters);
            let actual = match &resolved {
                Some(ImageEntryPoint::Program(program)) => Some(program.path),
                _ => None,
            };
            assert_eq!(
                actual, expected,
                "case {case:?}: expected the program at {expected:?}, got {resolved:?}"
            );
        }
    }

    /// RULE: an entry point naming a file ON THE IMAGE that this image holds no program for
    /// is answered by what it says about it, and never as a program.
    #[test]
    fn an_image_entry_point_the_image_holds_nothing_for_says_so() {
        // (case, the entry point, the submit's parameters, what the run says)
        let rows: Vec<(&str, &str, Option<&str>, &str)> = vec![
            (
                "a path the image holds nothing at",
                "local:///usr/lib/spark/examples/jars/not-an-example.jar",
                Some("--class org.apache.spark.examples.SparkPi"),
                IMAGE_PROGRAM_UNKNOWN,
            ),
            (
                "the examples JAR with no main class named",
                "local:///usr/lib/spark/examples/jars/spark-examples.jar",
                Some("--conf spark.executor.cores=1"),
                IMAGE_MAIN_CLASS_MISSING,
            ),
            (
                "the examples JAR with no parameters at all",
                "local:///usr/lib/spark/examples/jars/spark-examples.jar",
                None,
                IMAGE_MAIN_CLASS_MISSING,
            ),
            (
                "the examples JAR with a class this image does not run",
                "local:///usr/lib/spark/examples/jars/spark-examples.jar",
                Some("--class org.apache.spark.examples.SparkKMeans"),
                IMAGE_MAIN_CLASS_UNKNOWN,
            ),
        ];
        for (case, entry_point, parameters, expected) in rows {
            let resolved = image_entry_point(entry_point, parameters);
            let actual = match &resolved {
                Some(ImageEntryPoint::Unknown(detail)) => Some(*detail),
                _ => None,
            };
            assert_eq!(
                actual,
                Some(expected),
                "case {case:?}: expected {expected:?}, got {resolved:?}"
            );
        }
    }

    /// RULE: every program the image ships is named by at least one main class, carries
    /// source with this image's own bound rendered into it, and lives at a path of its own.
    #[test]
    fn every_image_program_is_named_and_carries_source() {
        let mut paths: Vec<&str> = Vec::new();
        for program in IMAGE_PROGRAMS {
            assert!(
                !program.main_classes.is_empty(),
                "the program at {:?} is named by no main class",
                program.path
            );
            let source = program.source();
            assert!(
                !source.trim().is_empty(),
                "the program at {:?} carries no source",
                program.path
            );
            assert!(
                !source.contains("@@"),
                "the program at {:?} ships with a placeholder left in it: {source:?}",
                program.path
            );
            paths.push(program.path);
        }
        let listed = paths.len();
        paths.sort_unstable();
        paths.dedup();
        assert_eq!(
            paths.len(),
            listed,
            "two programs are shipped at one path, got {paths:?}"
        );
    }

    /// RULE: the work an example of this image does is bounded by the IMAGE and not by the
    /// argument a submit carried — a partition count past the bound is held to it, one
    /// below it is the caller's own, and one that names no partitions at all still runs.
    #[test]
    fn an_example_runs_over_at_most_the_partitions_this_image_holds_it_to() {
        let source = IMAGE_PROGRAMS
            .iter()
            .find(|program| program.runs("org.apache.spark.examples.SparkPi"))
            .map(ImageProgram::source)
            .expect("the image ships the pi example");
        for held in [
            format!("MAX_PARTITIONS = {MAX_EXAMPLE_PARTITIONS}"),
            "slices = max(min(asked, MAX_PARTITIONS), 1)".to_string(),
        ] {
            assert!(
                source.contains(&held),
                "the example must carry {held:?}, got {source:?}"
            );
        }
        assert!(
            (1..=4).contains(&MAX_EXAMPLE_PARTITIONS),
            "the bound must keep one run's work inside the budget a submitted program is \
             given, got {MAX_EXAMPLE_PARTITIONS}"
        );
    }
}
