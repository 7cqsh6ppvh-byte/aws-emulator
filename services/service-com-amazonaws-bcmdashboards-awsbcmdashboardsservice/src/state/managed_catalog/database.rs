// SPDX-License-Identifier: CC0-1.0

//! The panels the `Database` entry publishes.
//!
//! Recorded here are: the eleven `WidgetId`s this entry publishes; the `SERVICE` values its
//! panels narrow the bill to ([`super::scopes::DATABASE_SERVICES`]), and the narrower list its
//! Savings-Plans-coverage panel carries — the database services a Savings Plan can cover
//! ([`super::scopes::SAVINGS_PLANS_DATABASE_SERVICES`]); the cost-per-service
//! panel in full — the unblended `STACK` graph grouped by service over the trailing year with
//! its published title and description; the published title, description and
//! `PURCHASE_TYPE` grouping of the committed-vs-flexible panel; the instance-cost panel in
//! full (its published title and description, its `STACK` graph of unblended cost, and a
//! MONTHLY query grouped by `INSTANCE_TYPE` over the trailing year); that the
//! cost-by-Region panel is drawn as a `BAR` graph and the published description it carries;
//! and the published title, description and `DATABASE_ENGINE` grouping of the panel that
//! reads the bill engine by engine. Three of its panels are the reservation
//! and commitment panels the catalog also publishes on another entry, so they are defined
//! once in [`super::shared_panels`].
//!
//! The remaining panels are this emulator's reading of the database bill under the ids the
//! catalog publishes for them: the record does not disclose their title, description or
//! query, and the model only bounds that text. What the record DOES state for them is which
//! `QueryParameters` member each runs, how it is drawn, the span it is published across, and
//! that one of them runs over the WHOLE bill rather than the database part of it.

use crate::ops::types::Widget;

use super::panels::{
    dimension_filter, graph_display, monthly_cost, panel, reservation_utilization,
    savings_plans_coverage, table_display, trailing_year, wide_panel, DIMENSION_DATABASE_ENGINE,
    DIMENSION_INSTANCE_TYPE, DIMENSION_PURCHASE_TYPE, DIMENSION_REGION, DIMENSION_SERVICE,
    METRIC_AMORTIZED_COST, METRIC_UNBLENDED_COST, PANEL_WIDTH_WIDE, VISUAL_TYPE_BAR,
    VISUAL_TYPE_STACK,
};
use super::scopes::{
    DATABASE_SERVICES, ELASTICACHE_SERVICE, RDS_SERVICE, SAVINGS_PLANS_DATABASE_SERVICES,
};
use super::shared_panels::{
    database_savings_plans_utilization, elasticache_reservation_coverage, rds_reservation_coverage,
};

/// The published `WidgetId`s of this entry's own panels, from its recorded detail read.
const WIDGET_ID_COST_PER_SERVICE: &str = "9cfcef554e56b7042da915140598b563";
const WIDGET_ID_COMMITTED_VS_FLEXIBLE: &str = "01216d7f7d6e870db27b792d5d0345a8";
const WIDGET_ID_SAVINGS_PLANS_COVERAGE: &str = "0d5ddc308ef25720bd8562bf4bba82b6";
const WIDGET_ID_COST_PER_REGION: &str = "423d943a56564575c875bdd732402fba";
const WIDGET_ID_ELASTICACHE_RESERVATION_UTILIZATION: &str = "559f2986324410639d4c80f5beb3cd0b";
const WIDGET_ID_COST_PER_DATABASE_ENGINE: &str = "721eb011eeaf1e687e19d7929defc99b";
const WIDGET_ID_COST_PER_INSTANCE_TYPE: &str = "c38bf72d2d4bc27a135ed376bd1fa3a4";
const WIDGET_ID_RDS_RESERVATION_UTILIZATION: &str = "fdef4552aa22ac47727c7ed8e5de4f84";

/// The eleven panels this entry publishes.
pub(super) fn widgets() -> Vec<Widget> {
    let databases = || dimension_filter(DIMENSION_SERVICE, &DATABASE_SERVICES);
    vec![
        panel(
            WIDGET_ID_COST_PER_SERVICE,
            "Database Cost Per Service",
            "Monthly unblended cost across top spending database services.",
            monthly_cost(
                METRIC_UNBLENDED_COST,
                &[DIMENSION_SERVICE],
                Some(databases()),
            ),
            graph_display(METRIC_UNBLENDED_COST, VISUAL_TYPE_STACK),
        ),
        panel(
            WIDGET_ID_COMMITTED_VS_FLEXIBLE,
            "Committed vs Flexible Database Spend",
            "Monthly amortized database cost split by purchase option.",
            monthly_cost(
                METRIC_AMORTIZED_COST,
                &[DIMENSION_PURCHASE_TYPE],
                Some(databases()),
            ),
            graph_display(METRIC_AMORTIZED_COST, VISUAL_TYPE_STACK),
        ),
        panel(
            WIDGET_ID_COST_PER_INSTANCE_TYPE,
            "Database Instance Cost",
            "Monthly unblended database cost by instance type.",
            monthly_cost(
                METRIC_UNBLENDED_COST,
                &[DIMENSION_INSTANCE_TYPE],
                Some(databases()),
            ),
            graph_display(METRIC_UNBLENDED_COST, VISUAL_TYPE_STACK),
        ),
        panel(
            WIDGET_ID_COST_PER_REGION,
            "Database Cost By Region",
            "Geographic distribution of monthly unblended database cost.",
            monthly_cost(
                METRIC_UNBLENDED_COST,
                &[DIMENSION_REGION],
                Some(databases()),
            ),
            graph_display(METRIC_UNBLENDED_COST, VISUAL_TYPE_BAR),
        ),
        // The one panel of this entry published over the WHOLE bill rather than the database
        // part of it: it is grouped by the engine a database charge runs, which is a reading
        // of the bill no service filter is needed for.
        wide_panel(
            WIDGET_ID_COST_PER_DATABASE_ENGINE,
            "Database Engine Cost",
            "Monthly unblended cost by database engine.",
            PANEL_WIDTH_WIDE,
            monthly_cost(METRIC_UNBLENDED_COST, &[DIMENSION_DATABASE_ENGINE], None),
            table_display(),
        ),
        // The commitment readings of the database bill: a utilization and a coverage query
        // rather than a cost one, each across twice the narrow span. A reservation is sold
        // for ONE service's usage, so each is narrowed to that charge alone.
        wide_panel(
            WIDGET_ID_ELASTICACHE_RESERVATION_UTILIZATION,
            "ElastiCache Reservation Utilization",
            "Shows whether purchased ElastiCache Reserved Instances are being fully used.",
            PANEL_WIDTH_WIDE,
            reservation_utilization(
                trailing_year(),
                &[],
                Some(dimension_filter(DIMENSION_SERVICE, &ELASTICACHE_SERVICE)),
            ),
            table_display(),
        ),
        wide_panel(
            WIDGET_ID_RDS_RESERVATION_UTILIZATION,
            "RDS Reservation Utilization",
            "Shows whether purchased RDS Reserved Instances are being fully used.",
            PANEL_WIDTH_WIDE,
            reservation_utilization(
                trailing_year(),
                &[],
                Some(dimension_filter(DIMENSION_SERVICE, &RDS_SERVICE)),
            ),
            table_display(),
        ),
        // The share of the eligible database spend the Savings Plans cover, narrowed to the
        // database services a Savings Plan can cover rather than to every database service
        // this entry reports.
        wide_panel(
            WIDGET_ID_SAVINGS_PLANS_COVERAGE,
            "Database Savings Plans Coverage",
            "Shows percentage of eligible database on-demand usage covered by Savings Plans.",
            PANEL_WIDTH_WIDE,
            savings_plans_coverage(
                trailing_year(),
                Some(dimension_filter(
                    DIMENSION_SERVICE,
                    &SAVINGS_PLANS_DATABASE_SERVICES,
                )),
            ),
            table_display(),
        ),
        // The commitment panels this entry shares with the dashboards published for the
        // commitments themselves.
        rds_reservation_coverage(),
        elasticache_reservation_coverage(),
        database_savings_plans_utilization(),
    ]
}
