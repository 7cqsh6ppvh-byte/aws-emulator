// SPDX-License-Identifier: CC0-1.0

//! The NETWORK MIGRATION INSIGHT concern of this service's state: the insights the
//! network-migration pipeline's producers record against a definition, which
//! `ListNetworkMigrationInsights` reports.
//!
//! An insight is one observation a producer made about a run: which definition and
//! execution it is about, which producer made it, the segment and construct it concerns,
//! how severe it is and the message it carries. The record holds exactly that, so a
//! listing reports what a producer recorded and computes nothing per read.

use std::time::SystemTime;

use super::*;

/// The most insights this store holds at a time — per account AND in total.
///
/// The emulator's own bound on the insight growth site, not a claim about any AWS quota:
/// the same reasoning as [`APPLICATION_QUOTA`]. Whatever records an insight goes through
/// [`ComAmazonawsMgnApplicationmigrationserviceState::insert_network_migration_insight`],
/// which refuses past the bound rather than growing the heap without end.
pub const NETWORK_MIGRATION_INSIGHT_QUOTA: usize = 10_000;

/// One stored network migration insight: one observation a producer recorded about one
/// run of one definition.
#[derive(Debug, Clone, Default)]
pub struct NetworkMigrationInsightRecord {
    /// The insight's own id, in the model's `InsightID` form.
    pub insight_id: String,
    /// The definition this insight is about.
    pub network_migration_definition_id: String,
    /// The execution it is about, or absent for an insight about the definition itself.
    pub network_migration_execution_id: Option<String>,
    /// The account the insight lives in, so one account's insights are never another's
    /// to read.
    pub account_id: String,
    /// The producer that recorded it, in the model's `InsightProducerID` form.
    pub producer_id: Option<String>,
    /// One of the model's `InsightProducerType` values (`API`, `JOB`).
    pub producer_type: Option<String>,
    /// One of the model's `InsightProducerName` values (the pipeline stage's name).
    pub producer_name: Option<String>,
    /// The segment the insight concerns, or absent for one about the whole run.
    pub segment_id: Option<String>,
    /// The construct the insight concerns, or absent for one about no single construct.
    pub construct_id: Option<String>,
    /// One of the model's `InsightLevel` values (`RUN`, `SEGMENT`, `CONSTRUCT`).
    pub insight_level: Option<String>,
    /// One of the model's `InsightType` values (`INFO`, `WARNING`, `ERROR`, …), which
    /// the listing's `insightTypes` filter selects on.
    pub insight_type: Option<String>,
    pub insight_code: Option<String>,
    pub insight_message: Option<String>,
    pub insight_topic: Option<String>,
    pub created_at: Option<SystemTime>,
}

impl NetworkMigrationInsightRecord {
    /// The `insightMessage` member: the stored message, or absent when the insight
    /// carries none of its parts.
    pub fn insight_message_shape(&self) -> Option<InsightMessage> {
        if self.insight_code.is_none()
            && self.insight_message.is_none()
            && self.insight_topic.is_none()
        {
            return None;
        }
        Some(InsightMessage {
            code: self.insight_code.clone(),
            message: self.insight_message.clone(),
            topic: self.insight_topic.clone(),
        })
    }

    /// This insight as the model's `NetworkMigrationInsight` structure — the shape
    /// `ListNetworkMigrationInsights` lists.
    pub fn to_shape(&self) -> NetworkMigrationInsightShape {
        NetworkMigrationInsightShape {
            network_migration_definition_id: Some(self.network_migration_definition_id.clone()),
            network_migration_execution_id: self.network_migration_execution_id.clone(),
            producer_id: self.producer_id.clone(),
            producer_type: self.producer_type.clone(),
            producer_name: self.producer_name.clone(),
            segment_id: self.segment_id.clone(),
            construct_id: self.construct_id.clone(),
            insight_id: Some(self.insight_id.clone()),
            insight_level: self.insight_level.clone(),
            insight_type: self.insight_type.clone(),
            insight_message: self.insight_message_shape(),
            created_at: self.created_at.map(to_date_time),
        }
    }
}

impl ComAmazonawsMgnApplicationmigrationserviceState {
    /// Every insight recorded against the definition `definition_id` names within
    /// `account_id`, in the order the producers recorded them. An insight of another
    /// account or of another definition is not part of this selection.
    pub fn network_migration_insights_of(
        &self,
        account_id: &str,
        definition_id: &str,
    ) -> Vec<&NetworkMigrationInsightRecord> {
        self.network_migration_insight_order
            .iter()
            .filter_map(|id| self.network_migration_insights.get(id))
            .filter(|insight| {
                insight.account_id == account_id
                    && insight.network_migration_definition_id == definition_id
            })
            .collect()
    }

    /// Record an insight, remembering its place in the order the producers recorded
    /// them.
    ///
    /// Answers whether it was stored, exactly as [`Self::insert_application`] does: a
    /// store already at [`NETWORK_MIGRATION_INSIGHT_QUOTA`] refuses rather than growing
    /// past the bound, and re-storing a known id keeps its place in the order rather
    /// than duplicating it.
    pub fn insert_network_migration_insight(
        &mut self,
        insight: NetworkMigrationInsightRecord,
    ) -> bool {
        let known = self
            .network_migration_insights
            .contains_key(&insight.insight_id);
        if !known && self.network_migration_insights.len() >= NETWORK_MIGRATION_INSIGHT_QUOTA {
            return false;
        }
        if !known {
            self.network_migration_insight_order
                .push(insight.insight_id.clone());
        }
        self.network_migration_insights
            .insert(insight.insight_id.clone(), insight);
        true
    }
}
