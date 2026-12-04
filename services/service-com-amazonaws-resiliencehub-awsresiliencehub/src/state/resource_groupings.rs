// SPDX-License-Identifier: CC0-1.0

//! What a resource grouping recommendation task PRODUCES: the grouping
//! recommendations `ListResourceGroupingRecommendations` reports.
//!
//! A grouping recommendation is the OUTPUT of one task
//! ([`super::grouping_recommendations`]): it proposes one Application Component for a
//! set of the application's resources that belong together, and it carries the
//! decision a caller has taken about it ("Accepted", "Rejected" or awaiting one,
//! the `GroupingRecommendationStatusType` values). So the recommendations are
//! computed ONCE, from the application's resources as they stood when the task was
//! started, and frozen on that task: a read never has to analyse anything, two
//! readers of one task cannot disagree about what it recommends, and a later edit of
//! the application's template cannot change what a finished analysis recommended —
//! the next task is what analyses the edited template.
//!
//! The ANALYSIS, in one sentence: the resources of the application that were defined
//! TOGETHER — in one CloudFormation stack, one Terraform state file, one Amazon EKS
//! cluster namespace or one resource group, which is what a resource's
//! `logicalResourceId` names — are the resources Resilience Hub recommends grouping
//! into one Application Component, as long as there are at least
//! [`MIN_GROUPED_RESOURCES`] of them and they are not grouped together already.
//! Which resources belong together is a judgement the real service makes from its own
//! analysis of them; the shared defining source is the relationship this emulator
//! HOLDS, so it is the one it recommends on, and resources that share no source have
//! no recorded relationship and are left alone rather than grouped on a guess.

use std::collections::{BTreeMap, BTreeSet};
use std::time::SystemTime;

use crate::ops::types::{
    GroupingAppComponent, GroupingRecommendation, GroupingResource, PhysicalResource,
    GROUPING_RECOMMENDATION_REJECTION_REASON_VALUES,
};

use super::{AppVersionContents, APP_COMMON_COMPONENT_ID, APP_COMMON_COMPONENT_TYPE};

/// The `GroupingRecommendationStatusType` a recommendation nobody has decided about
/// yet carries — one of [`crate::ops::types::GROUPING_RECOMMENDATION_STATUS_TYPE_VALUES`],
/// the enum the model gives `GroupingRecommendation$status`. A decision
/// (`AcceptResourceGroupingRecommendations`, `RejectResourceGroupingRecommendations`)
/// is what moves it off this value.
pub const GROUPING_RECOMMENDATION_STATUS_PENDING: &str = "PendingDecision";

/// The `GroupingRecommendationConfidenceLevel` of a recommendation whose resources
/// are none of them grouped into an Application Component of the caller's own, so
/// accepting it displaces no grouping anybody chose — one of
/// [`crate::ops::types::GROUPING_RECOMMENDATION_CONFIDENCE_LEVEL_VALUES`].
pub const CONFIDENCE_LEVEL_HIGH: &str = "High";

/// The same, for a recommendation at least one of whose resources already sits in an
/// Application Component the caller created: accepting it moves that resource out of
/// a grouping somebody chose, which is the weaker of the two levels the model's
/// `GroupingRecommendationConfidenceLevel` carries.
pub const CONFIDENCE_LEVEL_MEDIUM: &str = "Medium";

/// The fewest resources a grouping recommendation groups.
///
/// A "grouping" of one resource recommends nothing — the resource is already alone
/// wherever it sits — so a source holding a single resource of the application
/// produces no recommendation.
pub const MIN_GROUPED_RESOURCES: usize = 2;

/// The first segment of the name this service proposes for a recommended Application
/// Component, followed by the source the grouped resources were defined in.
///
/// `GroupingAppComponent$appComponentName` and `$appComponentId` target
/// `EntityName255` (`^[A-Za-z0-9][A-Za-z0-9_\-]{0,254}$`, `smithy_query query="shape"
/// shape="GroupingAppComponent"`) while a source name is free text, so the proposed
/// name is this prefix — which satisfies the pattern's first character whatever the
/// source is called — and the source name with every character the pattern does not
/// carry replaced by [`NAME_PLACEHOLDER`].
const RECOMMENDED_COMPONENT_NAME_PREFIX: &str = "grouping-";

/// What a character of a source name that `EntityName255` does not carry becomes in
/// the proposed component name; see [`RECOMMENDED_COMPONENT_NAME_PREFIX`].
const NAME_PLACEHOLDER: char = '-';

/// The longest `EntityName255` the model allows, so a proposed component name built
/// from a 255-character source name is still one.
const ENTITY_NAME_MAX_LENGTH: usize = 255;

/// The `logicalResourceId` member that names the CloudFormation stack a resource was
/// defined in — the first of the four sources [`defining_source`] reads, in the order
/// `LogicalResourceId` declares them.
const SOURCE_STACK: &str = "logicalStackName";

/// The same, for the Terraform state file a resource was defined in.
const SOURCE_TERRAFORM: &str = "terraformSourceName";

/// The same, for the Amazon EKS cluster namespace a resource was defined in.
const SOURCE_EKS: &str = "eksSourceName";

/// The same, for the resource group a resource belongs to.
const SOURCE_RESOURCE_GROUP: &str = "resourceGroupName";

/// The grouping recommendations a task started at `produced_at` over `version`
/// produces: one per source of that app version holding at least
/// [`MIN_GROUPED_RESOURCES`] of the application's resources that are not already
/// grouped together, in the order of the sources' own names so two tasks over one
/// template recommend the same groupings in the same order.
///
/// `version` is what the application's app version holds, and `None` — an
/// application nothing has been added to — has no resource to group and so no
/// grouping to recommend.
#[must_use]
pub fn recommended_groupings(
    version: Option<&AppVersionContents>,
    produced_at: SystemTime,
) -> Vec<GroupingRecommendation> {
    let Some(version) = version else {
        return Vec::new();
    };

    // Only the resources that are IN the application: an excluded resource is not
    // part of what Resilience Hub analyses, so it is not part of what it groups.
    let mut sources: BTreeMap<(&str, &str), Vec<&PhysicalResource>> = BTreeMap::new();
    for resource in version.included_resources() {
        if let Some(source) = defining_source(resource) {
            sources.entry(source).or_default().push(resource);
        }
    }

    // A recommended component is addressed by its name, so it cannot take the name
    // of a component the app version already holds, nor one an earlier
    // recommendation of this same task already proposed.
    let mut taken: BTreeSet<String> = version.app_components.keys().cloned().collect();
    let mut recommendations = Vec::new();
    for ((_member, source), grouped) in sources {
        if grouped.len() < MIN_GROUPED_RESOURCES || already_grouped_together(&grouped) {
            continue;
        }
        let name = free_component_name(source, &mut taken);
        // How much of the grouping is the service's own to make: the resources that
        // sit in no Application Component of the caller's. It is the confidence in
        // the recommendation ("Indicates the confidence level of the grouping
        // recommendation", `GroupingRecommendation$score`), so the level reported
        // beside it is read off the same count.
        let undisplaced = grouped
            .iter()
            .filter(|resource| grouping_component_ids(resource).is_empty())
            .count();
        let confidence_level = if undisplaced == grouped.len() {
            CONFIDENCE_LEVEL_HIGH
        } else {
            CONFIDENCE_LEVEL_MEDIUM
        };
        recommendations.push(GroupingRecommendation {
            grouping_recommendation_id: mint_grouping_recommendation_id(),
            grouping_app_component: GroupingAppComponent {
                app_component_id: name.clone(),
                app_component_name: name,
                // `AppComponent$type` is REQUIRED while this analysis reads nothing
                // that says which TIER the grouped resources belong to, so the
                // proposed component carries the application-wide type this service
                // gives a component it creates without one
                // ([`APP_COMMON_COMPONENT_TYPE`]).
                app_component_type: APP_COMMON_COMPONENT_TYPE.to_string(),
            },
            resources: grouped.iter().copied().map(as_grouping_resource).collect(),
            score: undisplaced as f64 / grouped.len() as f64,
            // "Indicates all the reasons available for rejecting a grouping
            // recommendation" (`GroupingRecommendation$recommendationReasons`): the
            // `GroupingRecommendationRejectionReason` values a caller may reject
            // this recommendation with.
            recommendation_reasons: GROUPING_RECOMMENDATION_REJECTION_REASON_VALUES
                .iter()
                .map(|reason| (*reason).to_string())
                .collect(),
            status: GROUPING_RECOMMENDATION_STATUS_PENDING.to_string(),
            confidence_level: confidence_level.to_string(),
            creation_time: super::wire_timestamp(produced_at),
            // The decision channel: a recommendation nobody has rejected states no
            // reason for a rejection.
            rejection_reason: None,
        });
    }
    recommendations
}

/// The source `resource` was defined in: which `logicalResourceId` member names it
/// and the name itself.
///
/// The members are read in the order `LogicalResourceId` declares them, so a resource
/// that names more than one is grouped by the first — and the MEMBER is part of the
/// key, so a stack and a Terraform state file that happen to share a name are two
/// sources rather than one.
fn defining_source(resource: &PhysicalResource) -> Option<(&'static str, &str)> {
    let logical = &resource.logical_resource_id;
    [
        (SOURCE_STACK, logical.logical_stack_name.as_deref()),
        (SOURCE_TERRAFORM, logical.terraform_source_name.as_deref()),
        (SOURCE_EKS, logical.eks_source_name.as_deref()),
        (SOURCE_RESOURCE_GROUP, logical.resource_group_name.as_deref()),
    ]
    .into_iter()
    .find_map(|(member, name)| {
        name.filter(|name| !name.is_empty())
            .map(|name| (member, name))
    })
}

/// The Application Components of the CALLER's that `resource` sits in.
///
/// The AppCommon component every app version carries ([`APP_COMMON_COMPONENT_ID`]) is
/// the application-wide one the service maintains itself, so it groups nothing: a
/// resource that sits in it alone is a resource nobody has grouped.
fn grouping_component_ids(resource: &PhysicalResource) -> BTreeSet<String> {
    source_app_component_ids(resource)
        .into_iter()
        .filter(|id| id != APP_COMMON_COMPONENT_ID)
        .collect()
}

/// The identifiers of the Application Components `resource` sits in, in the order it
/// holds them — "the identifier of the source AppComponents in which the resources
/// were previously grouped into" (`GroupingResource$sourceAppComponentIds`). A
/// component is addressed by its `id`, falling back to the `name` it was bound by for
/// one carrying none.
fn source_app_component_ids(resource: &PhysicalResource) -> Vec<String> {
    resource
        .app_components
        .as_deref()
        .unwrap_or_default()
        .iter()
        .map(|component| {
            component
                .id
                .clone()
                .unwrap_or_else(|| component.name.clone())
        })
        .collect()
}

/// Whether the resources of one source are grouped together ALREADY: every one of
/// them sits in the same Application Components of the caller's, and in at least one.
/// There is nothing to recommend about them.
fn already_grouped_together(grouped: &[&PhysicalResource]) -> bool {
    let mut sets = grouped.iter().copied().map(grouping_component_ids);
    let Some(first) = sets.next() else {
        return true;
    };
    !first.is_empty() && sets.all(|set| set == first)
}

/// One resource of a recommended grouping, as `GroupingResource` carries it: the
/// stored resource's own name, type and identifiers, and the components it is grouped
/// into today.
///
/// `GroupingResource$resourceName` is REQUIRED while `PhysicalResource$resourceName`
/// is not, so a resource stored without one is named by the `logicalResourceId`
/// identifier that addresses it within the app version.
fn as_grouping_resource(resource: &PhysicalResource) -> GroupingResource {
    GroupingResource {
        resource_name: resource
            .resource_name
            .clone()
            .unwrap_or_else(|| resource.logical_resource_id.identifier.clone()),
        resource_type: resource.resource_type.clone(),
        physical_resource_id: resource.physical_resource_id.clone(),
        logical_resource_id: resource.logical_resource_id.clone(),
        source_app_component_ids: source_app_component_ids(resource),
    }
}

/// A proposed component name for the source `source` that nothing has taken yet,
/// recording it as taken.
///
/// The name is [`RECOMMENDED_COMPONENT_NAME_PREFIX`] and the source's own name, which
/// is what tells a caller which of its sources the recommendation is about. A name
/// already in use — a component the app version holds, or one an earlier
/// recommendation proposed, both reachable because distinct sources can be named
/// alike once the characters `EntityName255` does not carry are replaced — takes a
/// counted suffix instead, so two recommendations never propose one name.
fn free_component_name(source: &str, taken: &mut BTreeSet<String>) -> String {
    let stem = format!(
        "{RECOMMENDED_COMPONENT_NAME_PREFIX}{}",
        source
            .chars()
            .map(|character| if is_entity_name_character(character) {
                character
            } else {
                NAME_PLACEHOLDER
            })
            .collect::<String>()
    );
    let mut candidate = truncated(&stem, ENTITY_NAME_MAX_LENGTH);
    let mut suffix = 1_u32;
    while taken.contains(&candidate) {
        suffix += 1;
        let tail = format!("-{suffix}");
        candidate = format!(
            "{}{tail}",
            truncated(&stem, ENTITY_NAME_MAX_LENGTH - tail.len())
        );
    }
    taken.insert(candidate.clone());
    candidate
}

/// Whether `character` is one `EntityName255` carries after its first — the pattern
/// `^[A-Za-z0-9][A-Za-z0-9_\-]{0,254}$` the proposed component name satisfies.
fn is_entity_name_character(character: char) -> bool {
    character.is_ascii_alphanumeric() || character == '_' || character == '-'
}

/// `value` cut to at most `limit` characters. Every character of a proposed name is
/// ASCII by construction, so this is also its length in bytes.
fn truncated(value: &str, limit: usize) -> String {
    value.chars().take(limit).collect()
}

/// The identifier one grouping recommendation is addressed by — the handle
/// `GroupingRecommendation$groupingRecommendationId` carries and the one
/// `AcceptResourceGroupingRecommendations` and
/// `RejectResourceGroupingRecommendations` take.
///
/// The model constrains it by LENGTH alone (`String255`), so this is an OPAQUE
/// handle, exactly as a task's own is
/// ([`super::grouping_recommendations::mint_grouping_id`]): a fresh version-4 UUID,
/// carrying nothing of the request, of the analysis instant or of any ordering a
/// client could read another recommendation's handle out of.
#[must_use]
pub fn mint_grouping_recommendation_id() -> String {
    ::uuid::Uuid::new_v4().hyphenated().to_string()
}
