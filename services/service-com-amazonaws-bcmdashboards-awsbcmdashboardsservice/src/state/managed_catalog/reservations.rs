// SPDX-License-Identifier: CC0-1.0

//! The panels the `Reservations` entry publishes.
//!
//! Recorded here are: the thirteen `WidgetId`s this entry publishes; the EC2
//! cost-by-instance-type panel in full — its published title and description, its wider
//! layout, its `BAR` graph of unblended cost and the `costAndUsage` query grouped by instance
//! type over the EC2 services; the EC2 reservation-coverage and reservation-utilization
//! panels' published descriptions, their wider layout and the one `SERVICE` value each is
//! narrowed to; the RDS cost-by-instance-type panel in full (a `BAR` graph of unblended
//! cost over a MONTHLY `costAndUsage` query grouped by instance type and narrowed to the
//! relational-database charge, and NOT a coverage query); the Redshift cost-by-instance-type
//! panel in full (its published title and description, its `INSTANCE_TYPE` grouping and the
//! one `SERVICE` value it is narrowed to) and the Redshift reservation-coverage panel in full
//! (its published title and description and the one `SERVICE` value it is narrowed to); and
//! that the panel reporting what the reservations themselves cost graphs UNBLENDED cost as a
//! `BAR` and states its scope as a `SERVICE` filter. Four of this entry's panels are
//! the EC2 and database reservation panels the catalog also publishes on the dashboard of
//! the spend they cover, so they are defined once in [`super::shared_panels`].
//!
//! The remaining panels are this emulator's reading of the reserved part of the bill under
//! the ids the catalog publishes for them: the record does not disclose their title,
//! description or query, and the model only bounds that text. What the record DOES state for
//! them is which `QueryParameters` member each runs, how it is drawn and the span it is
//! published across.

use crate::ops::types::Widget;

use super::panels::{
    dimension_filter, graph_display, monthly_cost, reservation_coverage, table_display,
    trailing_year, wide_panel, DIMENSION_INSTANCE_TYPE, DIMENSION_LINKED_ACCOUNT,
    DIMENSION_PURCHASE_TYPE, DIMENSION_REGION, DIMENSION_SERVICE, DIMENSION_TENANCY,
    METRIC_UNBLENDED_COST, PANEL_WIDTH_WIDE, VISUAL_TYPE_BAR,
};
use super::scopes::{
    EC2_COMPUTE_SERVICE, EC2_SERVICES, RDS_SERVICE, REDSHIFT_SERVICE, RESERVABLE_SERVICES,
};
use super::shared_panels::{
    ec2_reservation_coverage, ec2_reservation_utilization, elasticache_reservation_coverage,
    rds_reservation_coverage,
};

/// The published `WidgetId`s of this entry's own panels, from its recorded detail read.
const WIDGET_ID_EC2_COST_PER_INSTANCE_TYPE: &str = "77e82a3edc9e977a00c56ba2e80842af";
const WIDGET_ID_RDS_COST_PER_INSTANCE_TYPE: &str = "c9f6e32918eb4dac492753fcaead75d4";
const WIDGET_ID_EC2_COST_PER_REGION: &str = "539c389259acdcf07bec62ac4161446e";
const WIDGET_ID_COVERAGE_PER_ACCOUNT: &str = "ad7743135629887f412539aba11687a7";
const WIDGET_ID_RESERVED_INSTANCE_COST: &str = "c1cf6a66575e56af84757e176f34bf0e";
const WIDGET_ID_EC2_COST_PER_TENANCY: &str = "cea32ea06a810136bfe98f419c077616";
const WIDGET_ID_COVERAGE_PER_INSTANCE_TYPE: &str = "dbd67a9ddce0bf151bc13d92f6d64170";
const WIDGET_ID_REDSHIFT_RESERVATION_COVERAGE: &str = "e405c05549af8c0591a81d7d63f10c24";
const WIDGET_ID_REDSHIFT_COST_PER_INSTANCE_TYPE: &str = "e5c0db177b28e60f14ff86415df385fb";

/// The thirteen panels this entry publishes.
pub(super) fn widgets() -> Vec<Widget> {
    let ec2 = || dimension_filter(DIMENSION_SERVICE, &EC2_SERVICES);
    let ec2_instances = || dimension_filter(DIMENSION_SERVICE, &EC2_COMPUTE_SERVICE);
    let reservable = || dimension_filter(DIMENSION_SERVICE, &RESERVABLE_SERVICES);
    vec![
        // The cost of the usage a reservation applies to, instance type by instance type:
        // one panel for the EC2 charge and one for the relational-database charge.
        wide_panel(
            WIDGET_ID_EC2_COST_PER_INSTANCE_TYPE,
            "EC2 Cost By Instance Type",
            "Monthly unblended EC2 cost by instance type.",
            PANEL_WIDTH_WIDE,
            monthly_cost(
                METRIC_UNBLENDED_COST,
                &[DIMENSION_INSTANCE_TYPE],
                Some(ec2()),
            ),
            graph_display(METRIC_UNBLENDED_COST, VISUAL_TYPE_BAR),
        ),
        wide_panel(
            WIDGET_ID_RDS_COST_PER_INSTANCE_TYPE,
            "RDS Cost By Instance Type",
            "Monthly unblended RDS cost by instance type.",
            PANEL_WIDTH_WIDE,
            monthly_cost(
                METRIC_UNBLENDED_COST,
                &[DIMENSION_INSTANCE_TYPE],
                Some(dimension_filter(DIMENSION_SERVICE, &RDS_SERVICE)),
            ),
            graph_display(METRIC_UNBLENDED_COST, VISUAL_TYPE_BAR),
        ),
        wide_panel(
            WIDGET_ID_REDSHIFT_COST_PER_INSTANCE_TYPE,
            "Redshift Cost By Instance Type",
            "Monthly unblended Redshift cost by instance type.",
            PANEL_WIDTH_WIDE,
            monthly_cost(
                METRIC_UNBLENDED_COST,
                &[DIMENSION_INSTANCE_TYPE],
                Some(dimension_filter(DIMENSION_SERVICE, &REDSHIFT_SERVICE)),
            ),
            graph_display(METRIC_UNBLENDED_COST, VISUAL_TYPE_BAR),
        ),
        // What the reservations themselves cost, across the charges a Reserved Instance is
        // sold for: the bill of those services split by purchase type, so the committed part
        // reads beside the flexible one.
        wide_panel(
            WIDGET_ID_RESERVED_INSTANCE_COST,
            "Reserved Instance Cost",
            "Monthly unblended cost of the usage you hold Reserved Instances for, by purchase \
             type.",
            PANEL_WIDTH_WIDE,
            monthly_cost(
                METRIC_UNBLENDED_COST,
                &[DIMENSION_PURCHASE_TYPE],
                Some(reservable()),
            ),
            graph_display(METRIC_UNBLENDED_COST, VISUAL_TYPE_BAR),
        ),
        wide_panel(
            WIDGET_ID_EC2_COST_PER_REGION,
            "EC2 Cost By Region",
            "Monthly unblended EC2 cost by Region.",
            PANEL_WIDTH_WIDE,
            monthly_cost(METRIC_UNBLENDED_COST, &[DIMENSION_REGION], Some(ec2())),
            graph_display(METRIC_UNBLENDED_COST, VISUAL_TYPE_BAR),
        ),
        wide_panel(
            WIDGET_ID_EC2_COST_PER_TENANCY,
            "EC2 Cost By Tenancy",
            "Monthly unblended EC2 cost by instance tenancy.",
            PANEL_WIDTH_WIDE,
            monthly_cost(
                METRIC_UNBLENDED_COST,
                &[DIMENSION_TENANCY],
                Some(ec2_instances()),
            ),
            graph_display(METRIC_UNBLENDED_COST, VISUAL_TYPE_BAR),
        ),
        // The coverage readings: how much of the eligible usage the reservations cover,
        // overall and broken down, each a `reservationCoverage` query drawn as a table. A
        // coverage reading is only defined over usage a reservation is sold for, so each is
        // narrowed to that charge rather than run over the whole bill.
        wide_panel(
            WIDGET_ID_REDSHIFT_RESERVATION_COVERAGE,
            "Redshift Reservation Coverage",
            "Shows percentage of eligible Redshift usage covered by Reserved Instances.",
            PANEL_WIDTH_WIDE,
            reservation_coverage(
                trailing_year(),
                &[],
                Some(dimension_filter(DIMENSION_SERVICE, &REDSHIFT_SERVICE)),
            ),
            table_display(),
        ),
        wide_panel(
            WIDGET_ID_COVERAGE_PER_INSTANCE_TYPE,
            "Reservation Coverage By Instance Type",
            "Shows percentage of eligible EC2 usage covered by Reserved Instances, by \
             instance type.",
            PANEL_WIDTH_WIDE,
            reservation_coverage(
                trailing_year(),
                &[DIMENSION_INSTANCE_TYPE],
                Some(ec2_instances()),
            ),
            table_display(),
        ),
        wide_panel(
            WIDGET_ID_COVERAGE_PER_ACCOUNT,
            "Reservation Coverage By Account",
            "Shows percentage of eligible EC2 usage covered by Reserved Instances, by \
             account.",
            PANEL_WIDTH_WIDE,
            reservation_coverage(
                trailing_year(),
                &[DIMENSION_LINKED_ACCOUNT],
                Some(ec2_instances()),
            ),
            table_display(),
        ),
        // The reservation panels this entry shares with the dashboards of the spend the
        // reservations cover.
        ec2_reservation_utilization(),
        ec2_reservation_coverage(),
        rds_reservation_coverage(),
        elasticache_reservation_coverage(),
    ]
}
