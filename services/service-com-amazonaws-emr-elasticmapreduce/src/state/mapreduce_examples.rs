// SPDX-License-Identifier: CC0-1.0

//! `hadoop-mapreduce-examples`: the MapReduce EXAMPLES driver a cluster's nodes provide, as the
//! environment of a step's command line provides it.
//!
//! # The rule this module implements
//!
//! "command-runner.jar … lets you run commands on your cluster" (Amazon EMR documentation), so
//! a `command-runner.jar` step's arguments are a command line and what that command line does
//! is the step's own work. An Amazon EMR release that installs Hadoop installs that
//! distribution's own example programs beside it, and the driver they are invoked through takes
//! the example's name as its first argument with that example's operands after it. So a step
//! whose command is one of those examples RUNS it, and the step ends in the status it exited
//! with — zero when the example computed its answer, as `AddJobFlowSteps` documents.
//!
//! The one example this driver performs is `pi`, which "estimate[s] Pi using a quasi-Monte
//! Carlo method" (Apache Hadoop, the MapReduce examples driver): it takes the number of maps
//! and the samples per map, and its estimate is COMPUTED here from the sequence that method
//! uses — the Halton sequence over the unit square, with a sample counted inside the inscribed
//! circle when it lies within half a side of the centre — rather than printed as a constant.
//! Nothing is reported for an example that did not run: every other example, and every other
//! form of this one, is answered with `None`, which the session reports as a command it could
//! not run and the step then reports as work that was not run.
//!
//! This module is ONE PROGRAM of that command line's environment
//! ([`::service_common::posix_shell_session`], whose session-local utilities, bounds and
//! containment are stated there). NO host command, process or shell is started here, no host
//! path is opened and no socket is reached: the estimate is arithmetic.

use ::service_common::posix_shell_session::{
    command_base_name, EnvironmentPrograms, ProgramFiles, ProgramOutcome,
};

/// The name a command line invokes the examples driver by.
pub const EXAMPLES_PROGRAM: &str = "hadoop-mapreduce-examples";

/// The example this driver performs.
const PI_EXAMPLE: &str = "pi";

/// The status an example answers when it computed its answer.
const PERFORMED: i32 = 0;

/// How many samples ONE invocation draws, over all of its maps.
///
/// CHOSEN: the ceiling on what one step's command costs this host, far above the counts a
/// cluster's own example runs are asked for. An invocation asking for more is one this program
/// performs nothing of rather than one it answers a clipped estimate for.
const MAX_SAMPLES: u64 = 2_000_000;

/// How many maps ONE invocation may be asked for, which is how many input files the example
/// writes. CHOSEN for the same reason as [`MAX_SAMPLES`].
const MAX_MAPS: u64 = 1024;

/// How many decimal places the estimate is printed to, as the example prints it.
const ESTIMATE_PLACES: u32 = 20;

/// The two bases the quasi-Monte Carlo method draws its points in: the Halton sequence over the
/// unit square, which is "a low discrepancy sequence" the example takes its coordinates from
/// (Apache Hadoop, `QuasiMonteCarlo`).
const SEQUENCE_BASES: [u64; 2] = [2, 3];

/// The MapReduce examples the cluster's Hadoop distribution installs, as the environment of one
/// command of one step provides them.
///
/// It holds nothing: what an example answers follows from its own operands.
#[derive(Debug, Clone, Copy, Default)]
pub struct MapReduceExamples;

impl EnvironmentPrograms for MapReduceExamples {
    fn run(
        &self,
        name: &str,
        arguments: &[String],
        _files: &mut dyn ProgramFiles,
    ) -> Option<ProgramOutcome> {
        if command_base_name(name) != EXAMPLES_PROGRAM {
            return None;
        }
        ran_example(arguments)
    }
}

/// What ONE invocation of the examples driver answers, and `None` for an example this driver
/// performs nothing of.
///
/// The driver's first argument is the example's own name and the arguments after it are that
/// example's operands, which is how the driver is invoked whichever name the command line
/// reached it by.
#[must_use]
pub fn ran_example(arguments: &[String]) -> Option<ProgramOutcome> {
    let (example, operands) = arguments.split_first()?;
    match example.as_str() {
        PI_EXAMPLE => estimated_pi(operands),
        _ => None,
    }
}

/// `pi <maps> <samplesPerMap>`: the estimate that many samples come to, and the lines the
/// example prints around it.
///
/// The example writes one input file per map before the job runs, reports that it did, and
/// prints the estimate the job answered. An invocation whose operands are not two counts of at
/// least one, or that asks for more work than one command may spend ([`MAX_SAMPLES`],
/// [`MAX_MAPS`]), is one this program performs nothing of.
fn estimated_pi(operands: &[String]) -> Option<ProgramOutcome> {
    let [maps, samples] = operands else {
        return None;
    };
    let maps: u64 = maps.parse().ok().filter(|count| *count >= 1)?;
    let samples: u64 = samples.parse().ok().filter(|count| *count >= 1)?;
    if maps > MAX_MAPS || maps.checked_mul(samples)? > MAX_SAMPLES {
        return None;
    }
    let mut output = vec![
        format!("Number of Maps  = {maps}"),
        format!("Samples per Map = {samples}"),
    ];
    for map in 0..maps {
        output.push(format!("Wrote input for Map #{map}"));
    }
    output.push("Starting Job".to_string());
    let mut inside = 0u64;
    for map in 0..maps {
        // Each map draws the samples of its OWN stretch of the sequence, which is what gives
        // the maps of one job different points to count.
        let offset = map.saturating_mul(samples);
        for sample in 1..=samples {
            if lies_inside(offset.saturating_add(sample)) {
                inside = inside.saturating_add(1);
            }
        }
    }
    output.push(format!(
        "Estimated value of Pi is {}",
        estimate(inside, maps.saturating_mul(samples))
    ));
    Some(ProgramOutcome {
        status: PERFORMED,
        output,
    })
}

/// Whether the point at `index` of the sequence lies inside the circle inscribed in the unit
/// square: the method counts a sample in when it is within half a side of the centre.
fn lies_inside(index: u64) -> bool {
    let x = sequence_coordinate(index, SEQUENCE_BASES[0]) - 0.5;
    let y = sequence_coordinate(index, SEQUENCE_BASES[1]) - 0.5;
    x * x + y * y <= 0.25
}

/// One coordinate of the point at `index`: the radical inverse of the index in `base`, which is
/// what a Halton sequence's coordinate in that base is.
fn sequence_coordinate(index: u64, base: u64) -> f64 {
    let mut left = index;
    let mut place = 1.0 / base as f64;
    let mut value = 0.0;
    while left > 0 {
        value += (left % base) as f64 * place;
        left /= base;
        place /= base as f64;
    }
    value
}

/// The estimate `inside` samples out of `total` come to, printed to [`ESTIMATE_PLACES`] places
/// the way the example prints it: four times the share of the samples that lay inside, which is
/// the ratio of the circle's area to the square's.
///
/// The division is made in integers scaled by one place more than is printed and rounded at
/// that place, so the digits are the ratio's own rather than a binary floating-point reading of
/// it.
fn estimate(inside: u64, total: u64) -> String {
    let scale = 10u128.pow(ESTIMATE_PLACES);
    if total == 0 {
        return format!("0.{:0width$}", 0, width = ESTIMATE_PLACES as usize);
    }
    let scaled = 4u128
        .saturating_mul(u128::from(inside))
        .saturating_mul(scale.saturating_mul(10))
        / u128::from(total);
    let rounded = scaled.saturating_add(5) / 10;
    format!(
        "{}.{:0width$}",
        rounded / scale,
        rounded % scale,
        width = ESTIMATE_PLACES as usize
    )
}

#[cfg(test)]
mod tests {
    use super::{estimate, ran_example};

    /// RULE: the estimate is four times the share of the drawn samples that lay inside the
    /// inscribed circle, printed to twenty places, and an example this driver performs nothing
    /// of answers nothing at all.
    ///
    /// The rows span the smallest sample count, a count whose share is not a whole number, an
    /// example outside the driver's list and an invocation with the wrong operands.
    #[test]
    fn the_example_computes_its_estimate_and_every_other_form_answers_nothing() {
        // (case, arguments, the line the estimate is printed on)
        let rows: [(&str, &[&str], Option<&str>); 5] = [
            (
                "one sample, which lies inside",
                &["pi", "1", "1"],
                Some("Estimated value of Pi is 4.00000000000000000000"),
            ),
            (
                "ten samples over two maps",
                &["pi", "2", "5"],
                Some("Estimated value of Pi is 3.60000000000000000000"),
            ),
            ("an example outside the list", &["wordcount", "/in", "/out"], None),
            ("too few operands", &["pi", "4"], None),
            ("an operand that is no count", &["pi", "x", "4"], None),
        ];
        for (case, arguments, expected) in rows {
            let words: Vec<String> = arguments.iter().map(|word| (*word).to_string()).collect();
            let answered = ran_example(&words);
            match expected {
                Some(line) => {
                    let outcome = answered
                        .unwrap_or_else(|| panic!("case {case:?}: expected the example to run"));
                    assert_eq!(outcome.status, 0, "case {case:?}: got {outcome:?}");
                    assert!(
                        outcome.output.iter().any(|written| written == line),
                        "case {case:?}: expected {line:?}, got {:?}",
                        outcome.output
                    );
                }
                None => assert!(
                    answered.is_none(),
                    "case {case:?}: expected no answer, got {answered:?}"
                ),
            }
        }
        // The estimate rounds at the place after the last one printed rather than truncating.
        assert_eq!(
            estimate(2, 3),
            "2.66666666666666666667",
            "the estimate is printed to twenty rounded places"
        );
    }
}
