// SPDX-License-Identifier: CC0-1.0

//! The panels the `Cost Overview and Trends` entry publishes.
//!
//! This is the entry whose detail read the wire record spells out furthest. Recorded here
//! are: the ten `WidgetId`s it publishes; the forecast panel in full (its title,
//! description, layout, `BAR` graph of unblended cost and the `costAndUsage` query whose
//! range runs into the forecast window); the published title of the by-top-services panel
//! and its description; the published title and description of the cost-efficiency panel,
//! with its `costEfficiency` query, its range and its `EfficiencyScore` graph; the
//! purchase-type panel's description and its query; the budget panel's `budget` query, its
//! description and its wider layout; the two panels drawn as tables, the published title,
//! description and `SERVICE` grouping of the wider of them, and that the other is drawn at
//! the narrow span; and, for the two remaining graph panels, that each graphs `UnblendedCost`
//! over an UNFILTERED monthly `costAndUsage` query — one of them grouped by
//! `LINKED_ACCOUNT` and drawn `STACK`.
//!
//! Recorded too is the prose of the four panels that read the TOTAL bill a different way
//! each: the published description of the by-region, by-charge-type and by-account panels,
//! and the published title and description of the panel that reads it operation by
//! operation.
//!
//! The remaining prose is this emulator's, written to the reading each published panel
//! carries: a title and a description are text the record does not disclose for every
//! panel, and the model only bounds them (`WidgetTitle` 2..50, `Description` 1..200).

use crate::ops::types::Widget;

use super::panels::{
    budgets, cost_and_usage, cost_efficiency, graph_display, monthly_cost, panel, table_display,
    trailing_quarter, trailing_year_with_forecast, wide_panel, DIMENSION_LINKED_ACCOUNT,
    DIMENSION_OPERATION, DIMENSION_PURCHASE_TYPE, DIMENSION_RECORD_TYPE, DIMENSION_REGION,
    DIMENSION_SERVICE, GRANULARITY_MONTHLY, METRIC_AMORTIZED_COST, METRIC_UNBLENDED_COST,
    PANEL_WIDTH_WIDE, SERIES_EFFICIENCY_SCORE, VISUAL_TYPE_BAR, VISUAL_TYPE_LINE,
    VISUAL_TYPE_STACK,
};

/// The published `WidgetId`s of this entry's panels, from its recorded detail read.
const WIDGET_ID_TOTAL_AND_FORECAST: &str = "a18b58807f3934dbcfebd21ad359afaa";
const WIDGET_ID_COST_EFFICIENCY: &str = "a15901be3f2d2c9f07f2c90938ca73d3";
const WIDGET_ID_COST_PER_SERVICE: &str = "2a7e51a22e1c00af3843c5cccb82b046";
const WIDGET_ID_COST_PER_REGION: &str = "35d71261755663fa7f5aa289556472ef";
const WIDGET_ID_COMMITTED_VS_FLEXIBLE: &str = "48381c58fdf60999c778deb93fc9284a";
const WIDGET_ID_OPERATION_TABLE: &str = "a7a5c864d98bfa0bcb1359bd4e3529f3";
const WIDGET_ID_SERVICE_TABLE: &str = "a80cc87050b1e60b97c65e38be2876ae";
const WIDGET_ID_COST_PER_CHARGE_TYPE: &str = "b8fe9c2e86f1737da142b62be6e865a8";
const WIDGET_ID_COST_PER_ACCOUNT: &str = "ce2a10fcd1ab3961dc32b6a3c595166c";
const WIDGET_ID_BUDGET_HEALTH: &str = "d771f500c22cacaa952f1bba40260445";

/// The ten panels this entry publishes.
pub(super) fn widgets() -> Vec<Widget> {
    vec![
        // The one panel whose range runs PAST the current month: it charts the bills to
        // date and the forecast for the months after them.
        panel(
            WIDGET_ID_TOTAL_AND_FORECAST,
            "Total Current And Forecasted Cost",
            "Historical monthly unblended cost with forecasted cost.",
            cost_and_usage(
                METRIC_UNBLENDED_COST,
                GRANULARITY_MONTHLY,
                trailing_year_with_forecast(),
                &[],
                None,
            ),
            graph_display(METRIC_UNBLENDED_COST, VISUAL_TYPE_BAR),
        ),
        panel(
            WIDGET_ID_COST_EFFICIENCY,
            "Overall Cost Efficiency",
            "Monthly cost efficiency score trend across your usage.",
            cost_efficiency(trailing_quarter(), &[]),
            graph_display(SERIES_EFFICIENCY_SCORE, VISUAL_TYPE_LINE),
        ),
        panel(
            WIDGET_ID_COST_PER_SERVICE,
            "Cost By Top Spending Services",
            "Top services driving your total monthly unblended cost.",
            monthly_cost(METRIC_UNBLENDED_COST, &[DIMENSION_SERVICE], None),
            graph_display(METRIC_UNBLENDED_COST, VISUAL_TYPE_STACK),
        ),
        panel(
            WIDGET_ID_COST_PER_REGION,
            "Cost By Region",
            "Geographic distribution of your total monthly unblended cost across AWS \
             regions.",
            monthly_cost(METRIC_UNBLENDED_COST, &[DIMENSION_REGION], None),
            graph_display(METRIC_UNBLENDED_COST, VISUAL_TYPE_STACK),
        ),
        panel(
            WIDGET_ID_COMMITTED_VS_FLEXIBLE,
            "Committed vs Flexible Spend",
            "Total monthly amortized cost split by purchase type.",
            monthly_cost(METRIC_AMORTIZED_COST, &[DIMENSION_PURCHASE_TYPE], None),
            graph_display(METRIC_AMORTIZED_COST, VISUAL_TYPE_STACK),
        ),
        // The two panels drawn as tables: the same monthly unblended cost the graphs above
        // chart, read operation by operation and service by service.
        panel(
            WIDGET_ID_OPERATION_TABLE,
            "Cost By API Operation",
            "Total monthly unblended cost breakdown by API operation.",
            monthly_cost(METRIC_UNBLENDED_COST, &[DIMENSION_OPERATION], None),
            table_display(),
        ),
        wide_panel(
            WIDGET_ID_SERVICE_TABLE,
            "Cost By Service Breakdown",
            "Tabular breakdown of monthly unblended costs by service.",
            PANEL_WIDTH_WIDE,
            monthly_cost(METRIC_UNBLENDED_COST, &[DIMENSION_SERVICE], None),
            table_display(),
        ),
        // The two remaining graph panels: the same unfiltered monthly unblended cost, read
        // by charge type and by account.
        panel(
            WIDGET_ID_COST_PER_CHARGE_TYPE,
            "Cost By Charge Type",
            "Total monthly unblended cost composition by charge type.",
            monthly_cost(METRIC_UNBLENDED_COST, &[DIMENSION_RECORD_TYPE], None),
            graph_display(METRIC_UNBLENDED_COST, VISUAL_TYPE_STACK),
        ),
        panel(
            WIDGET_ID_COST_PER_ACCOUNT,
            "Cost By Linked Account",
            "Total monthly unblended cost distribution across linked accounts in your \
             organization.",
            monthly_cost(METRIC_UNBLENDED_COST, &[DIMENSION_LINKED_ACCOUNT], None),
            graph_display(METRIC_UNBLENDED_COST, VISUAL_TYPE_STACK),
        ),
        // The budget panel reports the account's budgets themselves — the one panel of the
        // catalog whose query is the `budget` member of `QueryParameters` rather than a
        // cost-and-usage query, and it carries no filter, so it reports every budget the
        // account holds.
        wide_panel(
            WIDGET_ID_BUDGET_HEALTH,
            "Budget Health",
            "Visualizes your custom AWS Budgets, showing actual spend against budget limits \
             and forecasted spend.",
            PANEL_WIDTH_WIDE,
            budgets(None),
            table_display(),
        ),
    ]
}
