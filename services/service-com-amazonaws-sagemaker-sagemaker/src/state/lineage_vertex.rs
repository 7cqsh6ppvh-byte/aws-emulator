// SPDX-License-Identifier: CC0-1.0

//! The lineage-GRAPH slice of this service's state: what one lineage entity is as a VERTEX
//! of the graph the associations join, resolved out of the store the matching `Create*`
//! wrote to.
//!
//! The association slice ([`super::lineage_association`]) holds the EDGES and answers what a
//! reader reports about one END of an edge; this holds the one walk over the entity kinds an
//! `AssociationEntityArn` admits, so "does this ARN name an entity this account holds", "what
//! does an association report about that end" and "what does a lineage query report about that
//! vertex" are all answered from the same resolution and can never disagree.

use super::*;

/// The members of the modelled `LineageType` enum, i.e. the kinds of entity a lineage
/// VERTEX reports itself as (mirrored by the generated
/// `crate::ops::types::LINEAGE_TYPE_VALUES`). Named once here so the resolution below and
/// the query that filters on them compare the same strings rather than bare literals.
pub const LINEAGE_TYPE_ARTIFACT: &str = "Artifact";
/// See [`LINEAGE_TYPE_ARTIFACT`].
pub const LINEAGE_TYPE_ACTION: &str = "Action";
/// See [`LINEAGE_TYPE_ARTIFACT`].
pub const LINEAGE_TYPE_CONTEXT: &str = "Context";
/// See [`LINEAGE_TYPE_ARTIFACT`].
pub const LINEAGE_TYPE_TRIAL_COMPONENT: &str = "TrialComponent";

/// One lineage entity as the graph knows it: everything a reader of the entity — an
/// association's end, a vertex of a lineage query — reports about it, read out of the record
/// the matching create stored.
///
/// `name` is an `Option` because an artifact need not have one (`ArtifactName` is optional),
/// and `entity_type` because only three of the five entity kinds an `AssociationEntityArn`
/// admits carry a type of their own — an artifact's `ArtifactType`, an action's `ActionType`,
/// a context's `ContextType`. `lineage_type` is the member of the modelled `LineageType` enum
/// this entity's kind is, and `None` for an experiment: that enum names the four lineage
/// entity kinds and no experiment, so an experiment reports no lineage type rather than one
/// the enum does not carry. `source_uri` is the URI of the entity's own `Source` — for a trial
/// component, the ARN of the job that created it, which is what `VertexSource$SourceUri`
/// documents for one. `properties` is the map the entity HOLDS, empty for the two kinds that
/// model none.
#[derive(Debug, Clone)]
pub struct LineageEntity {
    pub name: Option<String>,
    pub entity_type: Option<String>,
    pub lineage_type: Option<String>,
    pub source_uri: Option<String>,
    pub properties: BTreeMap<String, String>,
    pub creation_time: SystemTime,
    pub last_modified_time: SystemTime,
}

impl ComAmazonawsSagemakerSagemakerState {
    /// The lineage entity `arn` names, or `None` when it names none this service holds in
    /// `region`.
    ///
    /// `AssociationEntityArn`'s modelled pattern admits five entity kinds — experiment,
    /// experiment-trial-component, artifact, action and context. Each is resolved against the
    /// store the matching create writes to, through [`entity_name_from_name_or_arn`], so an
    /// ARN naming another partition, service, Region or account names no entity here.
    pub fn lineage_entity(&self, region: &str, arn: &str) -> Option<LineageEntity> {
        // Every `AssociationEntityArn` IS an ARN (its pattern starts `^arn:`), so the
        // bare-name branch of `entity_name_from_name_or_arn` is unreachable from a lineage
        // request; guarded rather than assumed, so a bare name can never resolve to an entity
        // through this helper.
        if !arn.starts_with("arn:") {
            return None;
        }
        if entity_name_from_name_or_arn(arn, region, ARTIFACT_KIND).is_some() {
            // Every lineage store is keyed by the WHOLE ARN the create minted, which already
            // carries this request's Region and the emulator's account.
            return self.artifacts.get(arn).map(|artifact| LineageEntity {
                name: artifact.name.clone(),
                entity_type: Some(artifact.artifact_type.clone()),
                lineage_type: Some(LINEAGE_TYPE_ARTIFACT.to_string()),
                source_uri: Some(artifact.source.source_uri.clone()),
                properties: artifact.properties.clone(),
                creation_time: artifact.creation_time,
                last_modified_time: artifact.last_modified_time,
            });
        }
        if entity_name_from_name_or_arn(arn, region, ACTION_KIND).is_some() {
            return self.actions.get(arn).map(|action| LineageEntity {
                name: Some(action.name.clone()),
                entity_type: Some(action.action_type.clone()),
                lineage_type: Some(LINEAGE_TYPE_ACTION.to_string()),
                source_uri: Some(action.source.source_uri.clone()),
                properties: action.properties.clone(),
                creation_time: action.creation_time,
                last_modified_time: action.last_modified_time,
            });
        }
        if entity_name_from_name_or_arn(arn, region, CONTEXT_KIND).is_some() {
            // The context store is keyed by the whole ARN too (see [`context_key`]), so a
            // context `CreateContext` really stored is an entity the graph holds.
            return self.contexts.get(arn).map(|context| LineageEntity {
                name: Some(context.name.clone()),
                entity_type: Some(context.context_type.clone()),
                lineage_type: Some(LINEAGE_TYPE_CONTEXT.to_string()),
                source_uri: Some(context.source.source_uri.clone()),
                properties: context.properties.clone(),
                creation_time: context.creation_time,
                last_modified_time: context.last_modified_time,
            });
        }
        if let Some(name) = entity_name_from_name_or_arn(arn, region, TRIAL_COMPONENT_KIND) {
            // The trial-component store is keyed by the case-folded NAME (the name "is not
            // case-sensitive" per its model doc), so the lookup goes through the same key
            // `CreateTrialComponent` stored the record under.
            return self
                .trial_components
                .get(&entity_key(name))
                .map(|component| LineageEntity {
                    name: Some(component.name.clone()),
                    // A trial component models no type of its own: the type a reader reports
                    // for one would have to come from the `Source` of the job that emitted it,
                    // which `CreateTrialComponent` does not accept.
                    entity_type: None,
                    lineage_type: Some(LINEAGE_TYPE_TRIAL_COMPONENT.to_string()),
                    // "For a trial component, this is the ARN of the job that created it"
                    // (`VertexSource$SourceUri`), so a component created directly — which has
                    // no job behind it — reports none.
                    source_uri: component
                        .source
                        .as_ref()
                        .map(|source| source.source_arn.clone()),
                    properties: BTreeMap::new(),
                    creation_time: component.creation_time,
                    last_modified_time: component.last_modified_time,
                });
        }
        if let Some(name) = entity_name_from_name_or_arn(arn, region, EXPERIMENT_KIND) {
            // Same keying as the trial-component store, and for the same reason: an
            // `ExperimentEntityName` is unique per account and not case-sensitive, so
            // `CreateExperiment` filed the record under [`entity_key`] of the name.
            return self
                .experiments
                .get(&entity_key(name))
                .map(|experiment| LineageEntity {
                    name: Some(experiment.name.clone()),
                    entity_type: None,
                    // Not a member of the modelled `LineageType` enum: see [`LineageEntity`].
                    lineage_type: None,
                    source_uri: None,
                    properties: BTreeMap::new(),
                    creation_time: experiment.creation_time,
                    last_modified_time: experiment.last_modified_time,
                });
        }
        None
    }
}
