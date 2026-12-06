// SPDX-License-Identifier: CC0-1.0

//! The panels the `Compute` entry publishes.
//!
//! Recorded here are: the thirteen `WidgetId`s this entry publishes; the `SERVICE` values its
//! panels narrow the bill to ([`super::scopes::COMPUTE_SERVICES`]), and the narrower list its
//! Savings-Plans-coverage panel carries — the compute services a Savings Plan can cover
//! ([`super::scopes::SAVINGS_PLANS_COMPUTE_SERVICES`]); the cost-per-service
//! panel in full — the unblended `STACK` graph grouped by service over the trailing year with
//! its published title and description; the published title, description and
//! `PURCHASE_TYPE` grouping of the committed-vs-flexible panel; the published title,
//! description, `BAR` graph and `INSTANCE_TYPE` grouping of the cost-by-instance-type panel,
//! which the record shows drawn as a graph and NOT as a table; that the usage panel is
//! drawn as a `STACK` graph of `UsageQuantity` grouped by `USAGE_TYPE` and is published as
//! the EC2 running-hours panel, under that title and description; the published title,
//! description and `PLATFORM` grouping of the panel that splits the compute bill by
//! operating platform; and the published title and description of the on-demand panel.
//! Three of its panels are the EC2 and commitment panels the catalog also publishes on
//! another entry, so they are defined once in [`super::shared_panels`].
//!
//! The remaining panels are this emulator's reading of the compute bill under the ids the
//! catalog publishes for them: the record does not disclose their title, description or
//! query, and the model only bounds that text. What the record DOES state for them is which
//! `QueryParameters` member each runs, how it is drawn, the span it is published across, and
//! whether its scope is one `dimensions` filter or a compound `and` of two — which is what
//! the rows below carry.

use crate::ops::types::Widget;

use super::panels::{
    all_of, cost_and_usage, dimension_filter, graph_display, monthly_cost, panel,
    savings_plans_coverage, table_display, trailing_year, wide_panel, DIMENSION_INSTANCE_TYPE,
    DIMENSION_INSTANCE_TYPE_FAMILY, DIMENSION_LINKED_ACCOUNT, DIMENSION_PLATFORM,
    DIMENSION_PURCHASE_TYPE, DIMENSION_SERVICE, DIMENSION_USAGE_TYPE, DIMENSION_USAGE_TYPE_GROUP,
    GRANULARITY_MONTHLY, METRIC_AMORTIZED_COST, METRIC_UNBLENDED_COST, METRIC_USAGE_QUANTITY,
    PANEL_WIDTH_WIDE, VISUAL_TYPE_BAR, VISUAL_TYPE_STACK,
};
use super::scopes::{
    COMPUTE_SERVICES, EC2_RUNNING_HOURS_USAGE_TYPE_GROUP, PURCHASE_TYPE_COMMITTED,
    PURCHASE_TYPE_ON_DEMAND, PURCHASE_TYPE_SAVINGS_PLANS, SAVINGS_PLANS_COMPUTE_SERVICES,
};
use super::shared_panels::{
    compute_savings_plans_utilization, ec2_reservation_coverage, ec2_reservation_utilization,
};

/// The published `WidgetId`s of this entry's own panels, from its recorded detail read.
const WIDGET_ID_COST_PER_SERVICE: &str = "5b409f68aa9093525bfe5195b04cb975";
const WIDGET_ID_COMMITTED_VS_FLEXIBLE: &str = "548b95216f045ec2f5da23067f8e3768";
const WIDGET_ID_COST_PER_PLATFORM: &str = "0241f9abbdbd20e3d93b196f40678f0f";
const WIDGET_ID_COST_PER_ACCOUNT: &str = "064adb1bb9690bf0fa1c85e9876c9ae4";
const WIDGET_ID_COST_PER_INSTANCE_FAMILY: &str = "0874d882ac0b7b8d1343d6f54245ce8f";
const WIDGET_ID_SAVINGS_PLANS_COVERAGE: &str = "16d66087316cf44454a2efdc86c0e2cf";
const WIDGET_ID_USAGE_PER_USAGE_TYPE: &str = "176354389adbb656d157b533fd239069";
const WIDGET_ID_COST_PER_INSTANCE_TYPE: &str = "31d834ccdeedda0007ee07a0c2f5e811";
const WIDGET_ID_SAVINGS_PLANS_SPEND: &str = "f8b45d4e6069b5b3ba5ff44dfb5394b0";
const WIDGET_ID_ON_DEMAND_SPEND: &str = "da7ad4ebb647e09f893b338b1cf42ad4";

/// The thirteen panels this entry publishes.
pub(super) fn widgets() -> Vec<Widget> {
    let compute = || dimension_filter(DIMENSION_SERVICE, &COMPUTE_SERVICES);
    vec![
        panel(
            WIDGET_ID_COST_PER_SERVICE,
            "Cost Per Compute Service",
            "Monthly unblended cost across your top spending compute services.",
            monthly_cost(
                METRIC_UNBLENDED_COST,
                &[DIMENSION_SERVICE],
                Some(compute()),
            ),
            graph_display(METRIC_UNBLENDED_COST, VISUAL_TYPE_STACK),
        ),
        panel(
            WIDGET_ID_COMMITTED_VS_FLEXIBLE,
            "Committed vs Flexible Compute Spend",
            "Monthly amortized compute cost split by purchase type.",
            monthly_cost(
                METRIC_AMORTIZED_COST,
                &[DIMENSION_PURCHASE_TYPE],
                Some(compute()),
            ),
            graph_display(METRIC_AMORTIZED_COST, VISUAL_TYPE_STACK),
        ),
        panel(
            WIDGET_ID_COST_PER_INSTANCE_TYPE,
            "Compute Cost By Instance Type",
            "Monthly unblended compute cost by instance type.",
            monthly_cost(
                METRIC_UNBLENDED_COST,
                &[DIMENSION_INSTANCE_TYPE],
                Some(compute()),
            ),
            graph_display(METRIC_UNBLENDED_COST, VISUAL_TYPE_BAR),
        ),
        panel(
            WIDGET_ID_COST_PER_PLATFORM,
            "Cost By Platform",
            "Monthly unblended Linux vs Windows cost split.",
            monthly_cost(
                METRIC_UNBLENDED_COST,
                &[DIMENSION_PLATFORM],
                Some(compute()),
            ),
            graph_display(METRIC_UNBLENDED_COST, VISUAL_TYPE_BAR),
        ),
        panel(
            WIDGET_ID_COST_PER_INSTANCE_FAMILY,
            "Compute Cost By Instance Family",
            "Monthly unblended compute cost by instance type family.",
            monthly_cost(
                METRIC_UNBLENDED_COST,
                &[DIMENSION_INSTANCE_TYPE_FAMILY],
                Some(compute()),
            ),
            graph_display(METRIC_UNBLENDED_COST, VISUAL_TYPE_BAR),
        ),
        // The instance hours behind the cost above, selected by the usage-type group a bill
        // files them under rather than by service.
        panel(
            WIDGET_ID_USAGE_PER_USAGE_TYPE,
            "EC2 Running Hours",
            "Monthly EC2 running hours by usage type.",
            cost_and_usage(
                METRIC_USAGE_QUANTITY,
                GRANULARITY_MONTHLY,
                trailing_year(),
                &[DIMENSION_USAGE_TYPE],
                Some(dimension_filter(
                    DIMENSION_USAGE_TYPE_GROUP,
                    &EC2_RUNNING_HOURS_USAGE_TYPE_GROUP,
                )),
            ),
            graph_display(METRIC_USAGE_QUANTITY, VISUAL_TYPE_STACK),
        ),
        // The two panels scoped by a purchase type INSIDE the compute bill, so each states
        // its scope as a compound `and` of the service family and the purchase type.
        panel(
            WIDGET_ID_ON_DEMAND_SPEND,
            "On Demand Spend By Compute Service",
            "Monthly unblended on-demand spend for compute services.",
            monthly_cost(
                METRIC_UNBLENDED_COST,
                &[DIMENSION_SERVICE],
                Some(all_of(vec![
                    compute(),
                    dimension_filter(DIMENSION_PURCHASE_TYPE, &PURCHASE_TYPE_ON_DEMAND),
                ])),
            ),
            graph_display(METRIC_UNBLENDED_COST, VISUAL_TYPE_BAR),
        ),
        wide_panel(
            WIDGET_ID_COST_PER_ACCOUNT,
            "Amortized Compute Cost By Account",
            "Tabular breakdown of monthly amortized compute costs by account.",
            PANEL_WIDTH_WIDE,
            monthly_cost(
                METRIC_AMORTIZED_COST,
                &[DIMENSION_LINKED_ACCOUNT],
                Some(all_of(vec![
                    compute(),
                    dimension_filter(DIMENSION_PURCHASE_TYPE, &PURCHASE_TYPE_COMMITTED),
                ])),
            ),
            table_display(),
        ),
        panel(
            WIDGET_ID_SAVINGS_PLANS_SPEND,
            "Compute Savings Plans Spend",
            "Monthly amortized compute spend covered by your Savings Plans.",
            // The record shows this panel's scope as ONE `dimensions` filter, not the
            // compound `and` the two panels above carry, so the Savings Plans spend it
            // reports is the account's rather than the compute bill's alone.
            monthly_cost(
                METRIC_AMORTIZED_COST,
                &[DIMENSION_SERVICE],
                Some(dimension_filter(
                    DIMENSION_PURCHASE_TYPE,
                    &PURCHASE_TYPE_SAVINGS_PLANS,
                )),
            ),
            graph_display(METRIC_AMORTIZED_COST, VISUAL_TYPE_STACK),
        ),
        // The share of the eligible compute spend the Savings Plans cover: a coverage
        // reading, so it runs the `savingsPlansCoverage` query rather than a cost one, and
        // it is narrowed to the compute services a Savings Plan can cover rather than to
        // every compute service this entry reports.
        wide_panel(
            WIDGET_ID_SAVINGS_PLANS_COVERAGE,
            "Compute Savings Plans Coverage",
            "Shows percentage of eligible compute on-demand usage covered by Savings Plans.",
            PANEL_WIDTH_WIDE,
            savings_plans_coverage(
                trailing_year(),
                Some(dimension_filter(
                    DIMENSION_SERVICE,
                    &SAVINGS_PLANS_COMPUTE_SERVICES,
                )),
            ),
            table_display(),
        ),
        // The commitment panels this entry shares with the dashboards published for the
        // commitments themselves.
        ec2_reservation_utilization(),
        ec2_reservation_coverage(),
        compute_savings_plans_utilization(),
    ]
}
