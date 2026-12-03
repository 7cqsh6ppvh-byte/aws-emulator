// SPDX-License-Identifier: CC0-1.0

//! The ANALYSIS a performance analysis report carries: the insights the recorded DB
//! session activity of the analysed window holds, and the recommendations each insight
//! carries.
//!
//! `GetPerformanceAnalysisReport` documents a report as "the insights with
//! recommendations ... the description and recommendation fields", and
//! `ListPerformanceAnalysisReportRecommendations` as "recommendations for a performance
//! analysis report" — so the recommendations a report has are the ones its insights
//! carry, and both operations answer from the one analysis this module performs.
//!
//! The analysis measures nothing of its own. Its whole input is the activity the data
//! source's engine RECORDED inside the window ([`super::activity`]), so:
//!
//! * a window in which the engines recorded no activity yields NO insight, which is the
//!   honest finding for an idle resource rather than an invented one; and
//! * a window that held activity yields the finding that activity supports — which
//!   statements accounted for the window's DB load, and what share of it each one
//!   accounted for.
//!
//! The analysis runs ONCE, when the report is created, over the window the request named:
//! its findings are then persisted on the report
//! ([`super::AnalysisReportRecord::insights`]), so two reads of one report answer the
//! same insights, the same recommendations and the same recommendation ids.

use ::aws_smithy_types::DateTime;
use ::service_common::db_activity_samples::ActivitySample;

use super::activity;
use crate::ops::types::{Insight, Recommendation};

/// `Insight$InsightType`: "The type of insight. For example, `HighDBLoad`, `HighCPU`, or
/// `DominatingSQLs`." The finding this analysis can support from recorded session
/// activity is the last of the three: which statements the window's DB load was spent
/// running. The other two are claims about a load being HIGH, which needs a baseline for
/// the resource that nothing here holds.
pub const INSIGHT_TYPE_DOMINATING_SQLS: &str = "DominatingSQLs";

/// `Insight$Context`: "Indicates if the insight is causal or correlated insight."
/// (`ContextType` is `CAUSAL | CONTEXTUAL`.) The statements the sessions ran ARE the load
/// the window held, so the finding is causal rather than a correlation beside it.
pub const INSIGHT_CONTEXT_CAUSAL: &str = "CAUSAL";

/// The dimension group the analysis reads the window's statements from: statements
/// grouped by their DIGEST, so the same statement shape run with different literal values
/// is one finding rather than many.
const STATEMENT_GROUP: &str = "db.sql_tokenized";

/// The dimension of [`STATEMENT_GROUP`] that identifies the statement — the handle a
/// recommendation names the statement by, as `DescribeDimensionKeys` reports it.
const STATEMENT_ID_DIMENSION: &str = "db.sql_tokenized.id";

/// How many characters the suffix of a minted `InsightId` or recommendation id carries.
///
/// `Insight$InsightId` documents the form "For example, `insight-12345678901234567`" — a
/// prefix and 17 characters. Neither id is otherwise constrained by the model (both are
/// `String` with pattern `\S`), so the same shape is used for both.
const ID_SUFFIX_LEN: usize = 17;

/// The insights the analysis of the window `[start, end)` finds in `samples`, as the
/// report `report_id` reports them.
///
/// EMPTY for a window that held no activity, that is no window at all (an end at or
/// before its start), or whose activity names no statement — nothing is reported that the
/// recorded activity does not support.
#[must_use]
pub fn analysed_insights(
    report_id: &str,
    samples: &[ActivitySample],
    start: DateTime,
    end: DateTime,
) -> Vec<Insight> {
    let span = end.as_secs_f64() - start.as_secs_f64();
    if span <= 0.0 {
        return Vec::new();
    }
    // The window's own DB load: the active session seconds it holds over its length,
    // which is the figure `db.load.avg` reports for it.
    let load = activity::average_active_sessions(samples, span);
    if load <= 0.0 {
        return Vec::new();
    }
    // Ordered by the load each statement accounted for, the largest first, and bounded by
    // the same ceiling every other reader of this activity reports keys under — which is
    // also the modelled `MaxResults` maximum, so every recommendation of a report is
    // reachable through this operation's paging.
    let mut statements = activity::dimension_keys(samples, STATEMENT_GROUP, None, &[], span);
    statements.truncate(activity::MAX_REPORTED_KEYS);

    let insight_id = insight_id(report_id);
    let recommendations: Vec<Recommendation> = statements
        .iter()
        .filter(|statement| statement.total > 0.0)
        .filter_map(|statement| {
            // A statement the activity cannot identify is one no recommendation could
            // name, so it is left out rather than named as something else.
            let statement_id = statement.dimensions.get(STATEMENT_ID_DIMENSION)?;
            let share = statement.total / load * 100.0;
            Some(Recommendation {
                recommendation_id: Some(recommendation_id(&insight_id, statement_id)),
                // The sentence `Recommendation$RecommendationDescription` documents for
                // this finding ("Investigate the following SQLs that contributed to 100%
                // of the total DBLoad during that time period: sql-id"), with the share
                // and the statement taken from the analysed activity.
                recommendation_description: Some(format!(
                    "Investigate the following SQLs that contributed to {}% of the total \
                     DBLoad during that time period: {statement_id}",
                    rounded(share, 1)
                )),
                // "Detailed information about the recommendation, including steps to
                // resolve the performance issue": the steps are prose the real service
                // writes, which nothing here can derive from the activity, so the member
                // is absent rather than filled with invented advice.
                recommendation_details: None,
            })
        })
        .collect();
    if recommendations.is_empty() {
        return Vec::new();
    }

    vec![Insight {
        insight_id,
        insight_type: Some(INSIGHT_TYPE_DOMINATING_SQLS.to_string()),
        context: Some(INSIGHT_CONTEXT_CAUSAL.to_string()),
        // "The start time of the insight" and "The end time of the insight": the window
        // the finding was made over.
        start_time: Some(start),
        end_time: Some(end),
        // "The severity of the insight. The values are: Low, Medium, or High" is a
        // judgement against a baseline for the resource, which nothing here holds: it is
        // left out rather than reported under an invented grade.
        severity: None,
        // "List of supporting insights that provide additional factors for the insight":
        // this analysis makes one finding, with nothing beside it to support it.
        supporting_insights: None,
        description: Some(format!(
            "{} SQL statement(s) accounted for an average active session load of {} on \
             this data source over the analysed window.",
            recommendations.len(),
            rounded(load, 2)
        )),
        recommendations: Some(recommendations),
        // The metric data objects "containing metrics and references from the time range
        // while generating the insight" and the baseline timeframe's figures: this
        // analysis compares the window against no baseline, so neither is reported.
        insight_data: None,
        baseline_data: None,
    }]
}

/// The `InsightId` of the finding the analysis of the report `report_id` made.
///
/// A DIGEST of the report, so the finding keeps its id across reads and two reports never
/// share one; nothing of the request is in it. This analysis makes ONE finding per report,
/// which is why the report alone identifies it.
fn insight_id(report_id: &str) -> String {
    let digest = activity::stable_id(report_id);
    format!("insight-{}", &digest[..ID_SUFFIX_LEN])
}

/// The identifier of the recommendation that the insight `insight_id` makes about the
/// statement `statement_id` — the handle `RecommendationIds` filters on.
///
/// A digest of the finding it names, for the same reason: the id of a recommendation is
/// stable across reads of one report, and no two recommendations share one.
fn recommendation_id(insight_id: &str, statement_id: &str) -> String {
    let digest = activity::stable_id(&format!("{insight_id}\0{statement_id}"));
    format!("recommendation-{}", &digest[..ID_SUFFIX_LEN])
}

/// `value` rounded to `places` decimal places, as text.
///
/// A figure read out in prose is reported at the precision the sentence carries, so the
/// same analysis of the same activity always words it the same way.
fn rounded(value: f64, places: i32) -> String {
    let factor = 10f64.powi(places);
    format!("{}", (value * factor).round() / factor)
}

#[cfg(test)]
mod tests {
    use ::service_common::db_activity_samples::WaitEvent;

    use super::*;

    /// One sample of `active_seconds` at `at`, running `statement`.
    fn sample(at: f64, active_seconds: f64, statement: &str) -> ActivitySample {
        ActivitySample {
            at_epoch_seconds: at,
            active_seconds,
            wait_event: WaitEvent::on_cpu(),
            session_id: 42,
            user: "appuser".to_string(),
            host: "127.0.0.1".to_string(),
            database: "appdb".to_string(),
            application: String::new(),
            statement: statement.to_string(),
            statement_digest: statement.to_string(),
        }
    }

    /// The window every case below analyses.
    const START: f64 = 1_000.0;
    const END: f64 = 1_100.0;

    fn analyse(samples: &[ActivitySample]) -> Vec<Insight> {
        analysed_insights(
            "report-0123456789abcdef0",
            samples,
            DateTime::from_secs_f64(START),
            DateTime::from_secs_f64(END),
        )
    }

    #[test]
    fn a_window_that_held_no_activity_holds_no_finding() {
        // Each row is a case the analysis can support no finding for.
        let rows: &[(&str, Vec<ActivitySample>)] = &[
            ("a resource nothing ran on", Vec::new()),
            (
                "activity before the window",
                vec![sample(START - 10.0, 1.0, "SELECT 1")],
            ),
            (
                "activity after the window",
                vec![sample(END + 10.0, 1.0, "SELECT 1")],
            ),
        ];
        for (case, samples) in rows {
            // The samples of a window are selected before the analysis runs, so the
            // out-of-window rows are passed as the empty selection they produce.
            let inside: Vec<ActivitySample> = samples
                .iter()
                .filter(|sample| {
                    sample.at_epoch_seconds >= START && sample.at_epoch_seconds < END
                })
                .cloned()
                .collect();
            let insights = analyse(&inside);
            assert!(
                insights.is_empty(),
                "case {case}: expected no insight, got {insights:?}"
            );
        }
    }

    #[test]
    fn a_window_of_no_length_is_analysed_as_no_window() {
        let samples = vec![sample(START, 10.0, "SELECT 1")];
        for (case, end) in [("an end at the start", START), ("an end before it", START - 1.0)] {
            let insights = analysed_insights(
                "report-0123456789abcdef0",
                &samples,
                DateTime::from_secs_f64(START),
                DateTime::from_secs_f64(end),
            );
            assert!(
                insights.is_empty(),
                "case {case}: expected no insight, got {insights:?}"
            );
        }
    }

    #[test]
    fn each_statement_of_the_window_is_one_recommendation_of_its_share() {
        // Three statements of 50 / 30 / 20 active seconds in the window.
        let samples = vec![
            sample(START + 1.0, 20.0, "SELECT c FROM t WHERE id = ?"),
            sample(START + 2.0, 30.0, "UPDATE t SET c = ?"),
            sample(START + 3.0, 25.0, "SELECT * FROM big"),
            sample(START + 4.0, 25.0, "SELECT * FROM big"),
        ];
        let insights = analyse(&samples);
        assert_eq!(
            insights.len(),
            1,
            "case three statements: expected one insight, got {insights:?}"
        );
        let insight = &insights[0];
        assert_eq!(
            insight.insight_type.as_deref(),
            Some(INSIGHT_TYPE_DOMINATING_SQLS),
            "case three statements: expected the modelled insight type, got {:?}",
            insight.insight_type
        );
        let recommendations = insight.recommendations.clone().unwrap_or_default();
        let shares: Vec<String> = recommendations
            .iter()
            .map(|recommendation| {
                recommendation
                    .recommendation_description
                    .clone()
                    .unwrap_or_default()
            })
            .collect();
        assert_eq!(
            recommendations.len(),
            3,
            "case three statements: expected one recommendation each, got {shares:?}"
        );
        // Ordered by the load each accounted for: 50%, 30%, 20% of the window's load.
        for (index, expected) in ["50%", "30%", "20%"].iter().enumerate() {
            assert!(
                shares[index].contains(expected),
                "case the statement at {index}: expected a share of {expected}, got {:?}",
                shares[index]
            );
        }
        let ids: Vec<String> = recommendations
            .iter()
            .filter_map(|recommendation| recommendation.recommendation_id.clone())
            .collect();
        assert_eq!(
            ids.len(),
            recommendations.len(),
            "case three statements: expected every recommendation to carry an id, got {ids:?}"
        );
        let mut unique = ids.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(
            unique.len(),
            ids.len(),
            "case three statements: expected distinct ids, got {ids:?}"
        );
    }

    #[test]
    fn the_same_analysis_answers_the_same_ids_and_a_different_report_answers_others() {
        let samples = vec![sample(START + 1.0, 5.0, "SELECT 1")];
        let first = analyse(&samples);
        let again = analyse(&samples);
        assert_eq!(
            format!("{:?}", first),
            format!("{:?}", again),
            "case the same report twice: expected the same finding"
        );
        let other = analysed_insights(
            "report-fedcba98765432100",
            &samples,
            DateTime::from_secs_f64(START),
            DateTime::from_secs_f64(END),
        );
        assert_ne!(
            other[0].insight_id, first[0].insight_id,
            "case two reports: expected different insight ids, got {:?}",
            other[0].insight_id
        );
        assert_ne!(
            other[0].recommendations.as_ref().map(|list| list[0].recommendation_id.clone()),
            first[0].recommendations.as_ref().map(|list| list[0].recommendation_id.clone()),
            "case two reports: expected different recommendation ids"
        );
    }

    #[test]
    fn one_statement_accounts_for_the_whole_load() {
        let samples = vec![
            sample(START + 1.0, 1.0, "SELECT 1"),
            sample(START + 2.0, 1.0, "SELECT 1"),
        ];
        let insights = analyse(&samples);
        let recommendations = insights[0].recommendations.clone().unwrap_or_default();
        assert_eq!(
            recommendations.len(),
            1,
            "case one statement: expected one recommendation, got {recommendations:?}"
        );
        let description = recommendations[0]
            .recommendation_description
            .clone()
            .unwrap_or_default();
        assert!(
            description.contains("100%"),
            "case one statement: expected the whole load attributed to it, got {description:?}"
        );
        // The window's own load: 2 active seconds over 100 seconds of window.
        let reported = insights[0].description.clone().unwrap_or_default();
        assert!(
            reported.contains("0.02"),
            "case one statement: expected the window's load reported, got {reported:?}"
        );
    }
}
