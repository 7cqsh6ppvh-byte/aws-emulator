// SPDX-License-Identifier: CC0-1.0

//! The panels the `Savings Plans` entry publishes.
//!
//! Recorded here are: the eleven `WidgetId`s this entry publishes; the total-cost panel in
//! full — its published title and description, its `LINE` graph of unblended cost and its
//! unfiltered monthly `costAndUsage` query over the trailing year; the on-demand panel in
//! full, whose `STACK` graph is grouped by service and narrowed to the on-demand purchase
//! type, which is the spend a Savings Plan would cover; and the utilization panel in full —
//! its published title and description, its wider layout, the `table` display it carries
//! (and NO graph) and its `savingsPlansUtilization` query, monthly over the trailing year.
//! The record also shows which of the remaining panels run a `savingsPlansUtilization` or
//! `savingsPlansCoverage` query rather than a cost one, how each is drawn and the span it is
//! published across, that a utilization panel is narrowed to the KIND of plan it reports by
//! the `SAVINGS_PLANS_TYPE` dimension, and the published title and description of the
//! account-wide coverage panel. It also binds each panel of the SageMaker/EC2-Instance pairs
//! to its own `WidgetId`: the SageMaker utilization panel in full (its published title,
//! description and the plan kind it is narrowed to) and the SageMaker coverage panel in full
//! (its published title, description and the one `SERVICE` value it is narrowed to), with the
//! EC2-Instance utilization and EC2 coverage panels published under the other id of each pair.
//! Two of its panels are the commitment-utilization panels the
//! catalog also publishes on the dashboard of the spend they cover, so they are defined once
//! in [`super::shared_panels`].
//!
//! The remaining prose is this emulator's reading of the committed part of the bill under the
//! ids the catalog publishes for them: the record does not disclose their title or
//! description, and the model only bounds that text.

use crate::ops::types::Widget;

use super::panels::{
    dimension_filter, graph_display, monthly_cost, panel, savings_plans_coverage,
    savings_plans_utilization, table_display, trailing_year, wide_panel,
    DIMENSION_PURCHASE_TYPE, DIMENSION_SAVINGS_PLANS_TYPE, DIMENSION_SERVICE,
    METRIC_AMORTIZED_COST, METRIC_UNBLENDED_COST, PANEL_WIDTH_WIDE, VISUAL_TYPE_LINE,
    VISUAL_TYPE_STACK,
};
use super::scopes::{
    EC2_COMPUTE_SERVICE, PURCHASE_TYPE_ON_DEMAND, SAGEMAKER_SERVICE,
    SAVINGS_PLANS_TYPE_EC2_INSTANCE, SAVINGS_PLANS_TYPE_SAGEMAKER,
};
use super::shared_panels::{compute_savings_plans_utilization, database_savings_plans_utilization};

/// The published `WidgetId`s of this entry's own panels, from its recorded detail read.
const WIDGET_ID_TOTAL_COST: &str = "340ae1c358c30fe9d9971a29113bff00";
const WIDGET_ID_ON_DEMAND_PER_SERVICE: &str = "40d727374c54df419fc4b162a03cfbe7";
const WIDGET_ID_SAGEMAKER_COVERAGE: &str = "0e672c5eb0cd76722126002798c54ba7";
const WIDGET_ID_COMMITMENT_TABLE: &str = "347680899500e906f573587c8bc9a9c6";
const WIDGET_ID_EC2_INSTANCE_UTILIZATION: &str = "394418214c2967dbb8adc2e0974ea42a";
const WIDGET_ID_SAGEMAKER_UTILIZATION: &str = "3c990530b4b45ba456c93ccf6c0258aa";
const WIDGET_ID_COVERAGE: &str = "cd071457df17c5708f88c46d16a30bca";
const WIDGET_ID_EC2_COVERAGE: &str = "e856e20f051f124e39b20bd7982f5c83";
const WIDGET_ID_UTILIZATION: &str = "fb6d2f8cf6a44118f898249f8b55c962";

/// The eleven panels this entry publishes.
pub(super) fn widgets() -> Vec<Widget> {
    let on_demand = || dimension_filter(DIMENSION_PURCHASE_TYPE, &PURCHASE_TYPE_ON_DEMAND);
    vec![
        panel(
            WIDGET_ID_TOTAL_COST,
            "Total Cost",
            "Total monthly unblended cost across all services.",
            monthly_cost(METRIC_UNBLENDED_COST, &[], None),
            graph_display(METRIC_UNBLENDED_COST, VISUAL_TYPE_LINE),
        ),
        panel(
            WIDGET_ID_ON_DEMAND_PER_SERVICE,
            "On Demand Spend By Service",
            "Monthly unblended on-demand spend by service.",
            monthly_cost(
                METRIC_UNBLENDED_COST,
                &[DIMENSION_SERVICE],
                Some(on_demand()),
            ),
            graph_display(METRIC_UNBLENDED_COST, VISUAL_TYPE_STACK),
        ),
        // The cost of each purchase type side by side, as a table: committed spend beside
        // the on-demand spend a Savings Plan would cover.
        wide_panel(
            WIDGET_ID_COMMITMENT_TABLE,
            "Commitment Cost Breakdown",
            "Monthly amortized cost of each purchase type, as a table.",
            PANEL_WIDTH_WIDE,
            monthly_cost(METRIC_AMORTIZED_COST, &[DIMENSION_PURCHASE_TYPE], None),
            table_display(),
        ),
        // How far the Savings Plans the account holds are used: the whole commitment, and
        // then the commitment of each kind of plan on its own.
        wide_panel(
            WIDGET_ID_UTILIZATION,
            "Savings Plans Utilization",
            "Shows whether purchased Savings Plans are being fully used.",
            PANEL_WIDTH_WIDE,
            savings_plans_utilization(trailing_year(), None),
            table_display(),
        ),
        wide_panel(
            WIDGET_ID_EC2_INSTANCE_UTILIZATION,
            "EC2 Instance Savings Plans Utilization",
            "Shows whether purchased EC2 Instance Savings Plans are being fully used.",
            PANEL_WIDTH_WIDE,
            savings_plans_utilization(
                trailing_year(),
                Some(dimension_filter(
                    DIMENSION_SAVINGS_PLANS_TYPE,
                    &SAVINGS_PLANS_TYPE_EC2_INSTANCE,
                )),
            ),
            table_display(),
        ),
        wide_panel(
            WIDGET_ID_SAGEMAKER_UTILIZATION,
            "SageMaker Savings Plans Utilization",
            "Shows whether purchased SageMaker Savings Plans are being fully used.",
            PANEL_WIDTH_WIDE,
            savings_plans_utilization(
                trailing_year(),
                Some(dimension_filter(
                    DIMENSION_SAVINGS_PLANS_TYPE,
                    &SAVINGS_PLANS_TYPE_SAGEMAKER,
                )),
            ),
            table_display(),
        ),
        // The share of the eligible on-demand usage the Savings Plans cover: the account's
        // whole coverage, and then the coverage of the usage each kind of plan applies to.
        // A coverage panel reports that share itself, so it carries neither a grouping nor
        // a metric and is distinguished by the usage it is narrowed to.
        wide_panel(
            WIDGET_ID_COVERAGE,
            "Savings Plans Coverage",
            "Shows percentage of eligible on-demand usage covered by Savings Plans.",
            PANEL_WIDTH_WIDE,
            savings_plans_coverage(trailing_year(), None),
            table_display(),
        ),
        wide_panel(
            WIDGET_ID_EC2_COVERAGE,
            "EC2 Savings Plans Coverage",
            "Shows percentage of eligible EC2 on-demand usage covered by Savings Plans.",
            PANEL_WIDTH_WIDE,
            savings_plans_coverage(
                trailing_year(),
                Some(dimension_filter(DIMENSION_SERVICE, &EC2_COMPUTE_SERVICE)),
            ),
            table_display(),
        ),
        wide_panel(
            WIDGET_ID_SAGEMAKER_COVERAGE,
            "SageMaker Savings Plans Coverage",
            "Shows percentage of eligible SageMaker on-demand usage covered by Savings Plans.",
            PANEL_WIDTH_WIDE,
            savings_plans_coverage(
                trailing_year(),
                Some(dimension_filter(DIMENSION_SERVICE, &SAGEMAKER_SERVICE)),
            ),
            table_display(),
        ),
        // The utilization panels this entry shares with the dashboards of the spend the
        // Savings Plans cover.
        compute_savings_plans_utilization(),
        database_savings_plans_utilization(),
    ]
}
