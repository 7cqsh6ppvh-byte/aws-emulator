// SPDX-License-Identifier: CC0-1.0

//! AWS CodePipeline's published default-quota catalog.

use super::*;

/// One CodePipeline quota description for an UPPER bound: the service states them as `The
/// maximum number of <what the quota counts>`.
///
/// SOURCE: the recorded default-quota listing of `codepipeline`, which carries this form on
/// the rows this catalog can cite it for (the webhook plane and the parallel-execution
/// ceiling), so the service's rows are described through this one function rather than in a
/// voice written per row.
fn the_maximum_number_of(counted: &str) -> String {
    format!("The maximum number of {counted}")
}

/// One CodePipeline quota description for what a STAGE, a PIPELINE or a CONDITION may
/// hold: the service states what is "allowed in" that plane, as a sentence.
///
/// SOURCE: the recorded default-quota listing of `codepipeline`, which words every row
/// counted on one of those planes this way (the parallel-execution ceiling among them)
/// while its ACCOUNT-wide planes are counted "per region in an AWS account". One
/// constructor fills the class so two rows of it cannot drift apart.
fn allowed_in(counted: &str, plane: &str) -> String {
    the_maximum_number_of(&format!("{counted} allowed in a {plane}."))
}

/// [`allowed_in`] for a row AWS publishes with NO closing full stop.
///
/// SOURCE: the recorded default-quota listing of `codepipeline`, which carries the stop on
/// some rows of this class and not on others, so whether a row's sentence ends in one is a
/// published fact of that row rather than of the class.
fn allowed_in_unstopped(counted: &str, plane: &str) -> String {
    the_maximum_number_of(&format!("{counted} allowed in a {plane}"))
}

/// What a plane HOLDS, for a row AWS words without the "allowed" of [`allowed_in`]: the
/// parallel and sequential actions of a stage are published as being IN it.
///
/// SOURCE: the recorded default-quota listing of `codepipeline`, which words those two rows
/// this way and carries no closing stop on either.
fn held_in_unstopped(counted: &str, plane: &str) -> String {
    the_maximum_number_of(&format!("{counted} in a {plane}"))
}

/// The LOWER bound of what a stage or a pipeline may hold, in the same voice as
/// [`allowed_in`].
fn least_allowed_in(counted: &str, plane: &str) -> String {
    the_minimum_number_of(&format!("{counted} allowed in a {plane}."))
}

/// [`least_allowed_in`] for a row AWS publishes with no closing full stop, as
/// [`allowed_in_unstopped`] is to [`allowed_in`].
fn least_allowed_in_unstopped(counted: &str, plane: &str) -> String {
    the_minimum_number_of(&format!("{counted} allowed in a {plane}"))
}

/// One CodePipeline quota description for a LOWER bound: the fewest of something a pipeline
/// or a stage may hold, which the service publishes beside its upper bounds.
fn the_minimum_number_of(counted: &str) -> String {
    format!("The minimum number of {counted}")
}

/// One CodePipeline ACTION TIMEOUT: the span an action of one kind may run for before the
/// service times it out.
///
/// CodePipeline publishes a timeout as a plain COUNT — the recorded listing reports `Unit`
/// `None` on this class, which is why the span's unit is named in the row's own sentence
/// rather than in its `Unit` — so one constructor fills the class and no row of it states a
/// measured unit the service does not publish.
fn action_timeout(code: &str, quota_name: &str, hours: f64, description: &str) -> QuotaRow {
    quota(quota_name, hours).code(code).describe(description)
}

/// AWS CodePipeline's published default-quota catalog.
///
/// SOURCE: AWS's published Service Quotas data for the `codepipeline` service code (what
/// `aws service-quotas list-aws-default-service-quotas --service-code codepipeline` reports,
/// which is the "Quotas in AWS CodePipeline" page of the AWS CodePipeline User Guide), and
/// the recorded default-quota listing of that code for which `QuotaCode` names which quota,
/// for the `Total …` / `Minimum …` / `Maximum …` wording its rows carry and for each row's
/// unit and adjustability. CodePipeline publishes LOWER bounds beside its upper ones — the
/// fewest stages and actions a pipeline may have — so a row names which bound it is.
///
/// The account's pipeline plane (`L-78D200AD`) is the one row of this catalog the recorded
/// listing publishes as RAISABLE; the rest are published as ceilings that cannot be lifted.
///
/// The recorded listing names the code of the per-stage action ceiling (`L-570F1605`), of
/// the per-stage SEQUENTIAL action ceiling (`L-8DF1BAAD`) and of the CodeBuild action
/// timeout (`L-F7192911`), so those rows are published under those codes; the triggers plane
/// the first displaced is published under the code the second vacated, the
/// pipeline-structure size the third displaced is published under the code it vacated, and
/// the manual-approval timeout `L-8DF1BAAD` displaced is left with no code of its own and is
/// published under no row.
pub(in crate::state) fn codepipeline_quotas() -> Vec<QuotaRow> {
    vec![
        // The ceiling on executions in flight at once, which applies to a pipeline whose
        // execution mode runs them in PARALLEL.
        quota("Active executions per pipeline", 50.0)
            .code("L-0097A9B4")
            .fixed()
            .describe(&allowed_in(
                "active executions",
                "PARALLEL execution mode pipeline",
            )),
        quota("Total actions per pipeline", 1000.0)
            .code("L-1402209C")
            .fixed()
            .describe(&allowed_in_unstopped("actions", "pipeline")),
        quota("Total V2 type pipelines", 1000.0)
            .code("L-182AE5D8")
            .fixed()
            .describe(&the_maximum_number_of(
                "V2 type pipelines per region in an AWS account",
            )),
        // UNSOURCED BINDING: no source names the quota CodePipeline publishes under
        // `L-1E23CE75` — the CodeBuild action timeout it had carried is published under
        // `L-F7192911` — so the code carries the pipeline-structure size that binding
        // displaced rather than resolving to nothing.
        quota("Maximum size of a pipeline structure", 100.0)
            .code("L-1E23CE75")
            .unit("Kilobytes")
            .fixed()
            .describe("The maximum size, in kilobytes, of a pipeline structure."),
        quota("Total parallel actions per stage", 100.0)
            .code("L-2B3011E2")
            .fixed()
            .describe(&held_in_unstopped("parallel actions", "stage")),
        // UNSOURCED BINDING: no source names the quota CodePipeline publishes under
        // `L-31A751EC` — the sequential-actions ceiling it had carried is published under
        // `L-8DF1BAAD` — so the code carries the plane the sourced `L-570F1605` binding
        // displaced rather than resolving to nothing.
        quota("Total triggers per pipeline", 50.0)
            .code("L-31A751EC")
            .fixed()
            .describe(&allowed_in("triggers", "pipeline")),
        quota("Maximum actions per stage", 50.0)
            .code("L-3ECA8567")
            .fixed()
            .describe(&allowed_in("actions", "stage")),
        quota("Total variables per pipeline", 50.0)
            .code("L-447DD651")
            .describe(&allowed_in("variables", "pipeline")),
        quota("Total custom actions", 50.0)
            .code("L-519D5A90")
            .describe(&the_maximum_number_of(
                "custom actions per region in an AWS account",
            )),
        quota("Total actions per stage", 100.0)
            .code("L-570F1605")
            .fixed()
            .describe(&allowed_in_unstopped("actions", "stage")),
        quota("Total rules per condition", 5.0)
            .code("L-5AA45A27")
            .describe(&allowed_in("rules", "condition")),
        quota("Total conditions per stage", 5.0)
            .code("L-6F95DA01")
            .fixed()
            .describe(&allowed_in("conditions", "stage")),
        quota("Total pipelines", 1000.0)
            .code("L-78D200AD")
            .describe("The maximum number of pipelines per AWS Region in an AWS account."),
        // The source revision a pipeline may take in, whose megabytes are named in the
        // row's own sentence: this service publishes a measured limit of this class as a
        // plain count, the way it publishes its action timeouts.
        quota("Maximum revision size", 5.0)
            .code("L-87C878A5")
            .describe("The maximum size, in megabytes, of a source revision."),
        quota("Total sequential actions per stage", 100.0)
            .code("L-8DF1BAAD")
            .fixed()
            .describe(&held_in_unstopped("sequential actions", "stage")),
        action_timeout(
            "L-912817AD",
            "Maximum timeout for custom actions",
            24.0,
            "The maximum timeout, in hours, for a custom action.",
        ),
        action_timeout(
            "L-9D72EF0D",
            "Maximum timeout for Lambda invoke actions",
            20.0,
            "The maximum timeout, in minutes, for a Lambda invoke action.",
        )
        .fixed(),
        quota("Total stages per pipeline", 50.0)
            .code("L-A0A99E23")
            .fixed()
            .describe(&allowed_in_unstopped("stages", "pipeline")),
        action_timeout(
            "L-A95CB60D",
            "Maximum timeout for test actions",
            8.0,
            "The maximum timeout, in hours, for a test action.",
        )
        .fixed(),
        action_timeout(
            "L-ABB870A7",
            "Maximum timeout for deploy actions",
            1.0,
            "The maximum timeout, in hours, for a deploy action.",
        ),
        quota("Minimum actions", 1.0)
            .code("L-C57FFB43")
            .fixed()
            .describe(&least_allowed_in_unstopped("actions", "stage")),
        quota(
            "Total pipelines with change detection set to periodically checking for source \
             changes",
            300.0,
        )
        .code("L-C5885C1C")
        .fixed()
        .describe(&the_maximum_number_of(
            "pipelines per region with change detection set to periodically checking for \
             source changes",
        )),
        quota("Minimum stages per pipeline", 2.0)
            .code("L-C8CB041B")
            .fixed()
            .describe(&least_allowed_in("stages", "pipeline")),
        quota("Total tags per pipeline", 50.0)
            .code("L-CE1F2EE9")
            .describe(&allowed_in("tags", "pipeline")),
        quota("Total action types", 50.0)
            .code("L-DCBA35EE")
            .fixed()
            .describe(&the_maximum_number_of(
                "action types per region in an AWS account",
            )),
        action_timeout(
            "L-F2AD11A6",
            "Maximum timeout for source actions",
            1.0,
            "The maximum timeout, in hours, for a source action.",
        )
        .fixed(),
        // The CodeBuild action timeout: the hours a build or test action run by AWS
        // CodeBuild may take before CodePipeline times it out. The recorded listing
        // publishes it under this code.
        action_timeout(
            "L-F7192911",
            "AWS CodeBuild action timeout",
            8.0,
            "The length of time, in hours, before an AWS CodeBuild build action or test \
             action times out",
        )
        .fixed(),
        // The execution history a pipeline keeps, whose months are named by the quota's own
        // text, so the row publishes no measured unit.
        quota("Months of pipeline execution history", 12.0)
            .code("L-F8F56C9F")
            .fixed()
            .describe(&the_maximum_number_of(
                "months of pipeline execution history",
            )),
        quota("Total webhooks", 300.0)
            .code("L-FE939BB2")
            .describe(&the_maximum_number_of(
                "webhooks per region in an AWS account",
            )),
    ]
}
