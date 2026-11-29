// SPDX-License-Identifier: CC0-1.0

//! The EventBridge envelope a change to an APPROVAL RULE TEMPLATE is published as.
//!
//! # The rule this module implements
//!
//! A call this service accepts that changes an approval rule template is published onto
//! the account's default event bus ([`super::event_bus`]) with no opt-in and no
//! notification configuration, under the one `detail-type` a template's changes are
//! carried by ([`APPROVAL_RULE_TEMPLATE_CHANGE_DETAIL_TYPE`]). `detail.event` names the
//! change: the template's own lifecycle as [`EVENT_APPROVAL_RULE_TEMPLATE_CREATED`],
//! [`EVENT_APPROVAL_RULE_TEMPLATE_UPDATED`] and
//! [`EVENT_APPROVAL_RULE_TEMPLATE_DELETED`], and a change to which repositories hold the
//! template by the API call that made it (`associateApprovalRuleTemplateWithRepository`
//! and the three siblings below). Beside it the `detail` carries the template as the API
//! reports it — its name, the id the create minted, the digest of the content stored
//! under it, and its creation and last-modified instants in the layout CodeCommit spells
//! a template's dates in ([`template_event_date`]) — the identity whose call made the
//! change in `callerUserArn`, and the repositories the change REACHED, as
//! `detail.repositories` mapping each repository's name to its `repositoryId` and as
//! `resources` listing those repositories' ARNs. So a rule scoped by a template-name
//! prefix, or by one repository's ARN, receives the governance changes it is written for
//! without polling CodeCommit again, and a call this service REFUSES changes nothing, so
//! it publishes nothing.
//!
//! Every value is read off the STORED template and the stored repositories, so what is
//! published is what the next `GetApprovalRuleTemplate` and
//! `ListRepositoriesForApprovalRuleTemplate` report.
//!
//! # Where it is applied
//!
//! At every operation that changes a template or an association of one: the create, the
//! three updates (content, name and description — all three are the template being
//! updated), the delete, and the four association calls. The hop itself — the bus, the
//! `source`, the in-process client it is published through and the bound on how many
//! publications are in flight — is the one [`super::event_bus`] holds for every kind of
//! event this service publishes.

use super::*;

/// The `source` and the bus every event CodeCommit publishes carries, which are the
/// same for every kind of change: stated once in [`super::event_bus`] and re-exported
/// here, so a consumer of a template's events reads them from the module that renders
/// those events.
pub use super::event_bus::{DEFAULT_EVENT_BUS, EVENT_SOURCE};

/// The `detail-type` every change to an APPROVAL RULE TEMPLATE is published under: one
/// type for the whole class, with the change itself named by `detail.event`.
pub const APPROVAL_RULE_TEMPLATE_CHANGE_DETAIL_TYPE: &str =
    "CodeCommit Approval Rule Template Change";

/// `detail.event` values: the name each change to a template is published under.
///
/// The template's own lifecycle is named by what happened to it, and a change to WHICH
/// repositories hold the template is named by the API call that made it, so a consumer
/// can tell a single-repository association from a batch of them.
pub const EVENT_APPROVAL_RULE_TEMPLATE_CREATED: &str = "approvalRuleTemplateCreated";
pub const EVENT_APPROVAL_RULE_TEMPLATE_UPDATED: &str = "approvalRuleTemplateUpdated";
pub const EVENT_APPROVAL_RULE_TEMPLATE_DELETED: &str = "approvalRuleTemplateDeleted";
pub const EVENT_ASSOCIATE_APPROVAL_RULE_TEMPLATE_WITH_REPOSITORY: &str =
    "associateApprovalRuleTemplateWithRepository";
pub const EVENT_BATCH_ASSOCIATE_APPROVAL_RULE_TEMPLATE_WITH_REPOSITORIES: &str =
    "batchAssociateApprovalRuleTemplateWithRepositories";
pub const EVENT_DISASSOCIATE_APPROVAL_RULE_TEMPLATE_FROM_REPOSITORY: &str =
    "disassociateApprovalRuleTemplateFromRepository";
pub const EVENT_BATCH_DISASSOCIATE_APPROVAL_RULE_TEMPLATE_FROM_REPOSITORIES: &str =
    "batchDisassociateApprovalRuleTemplateFromRepositories";

/// The layout a template's `creationDate` and `lastModifiedDate` are spelled in inside
/// this event's `detail`, as the date library spells a format: the three-letter weekday,
/// the three-letter month, the zero-padded day of the month, the 24-hour time to the
/// SECOND, the literal `UTC` and the four-digit year — e.g. `Tue Nov 12 23:38:57 UTC
/// 2019`. The zone is fixed text because the instant itself is placed in UTC.
///
/// It is NOT the `@timestampFormat` the modelled `ApprovalRuleTemplate` shape reports
/// those same instants in: this is the event's own rendering of them, so it lives beside
/// the event rather than beside the projection.
const TEMPLATE_DATE_FORMAT: &str = "%a %b %d %H:%M:%S UTC %Y";

/// `at` as a template event spells a date.
///
/// The calendar fields come from the maintained date library rather than being counted
/// out here. An instant no calendar can place — further from the epoch than that library
/// reaches — names no time at all, so nothing is rendered for it rather than the
/// rendering of some other instant.
#[must_use]
pub fn template_event_date(at: SystemTime) -> String {
    let millis = to_date_time(at).to_millis().unwrap_or_default();
    ::chrono::DateTime::from_timestamp_millis(millis)
        .map(|placed| placed.format(TEMPLATE_DATE_FORMAT).to_string())
        .unwrap_or_default()
}

/// One repository a change to a template REACHED, as the event reports it.
///
/// Read off the stored repository, so the id in `detail.repositories` and the ARN in
/// `resources` are the ones `GetRepository` reports for it.
#[derive(Debug, Clone)]
pub struct ReachedRepository {
    pub name: String,
    pub repository_id: String,
    pub arn: String,
}

impl ReachedRepository {
    /// This repository as the event reports it.
    #[must_use]
    pub fn of(repository: &Repository) -> Self {
        Self {
            name: repository.name.clone(),
            repository_id: repository.repository_id.clone(),
            arn: repository.arn.clone(),
        }
    }
}

/// One change to a template, rendered from stored state and waiting to be published.
#[derive(Debug, Clone)]
#[must_use = "a change this service accepted is published onto the default event bus"]
pub struct ApprovalRuleTemplateChange {
    /// The Region the event is published in: the Region the changing call was signed
    /// for, which is the Region whose default bus an account's own events reach.
    pub region: String,
    /// The ARNs of the repositories the change reached, which the envelope carries as
    /// `resources`.
    pub resources: Vec<String>,
    /// WHEN the change happened, in epoch milliseconds.
    pub at: i64,
    /// The rendered `detail` of the event.
    pub detail: ::serde_json::Value,
}

impl ApprovalRuleTemplateChange {
    /// The envelope for one change to `template`, made by `caller_user_arn` in `region`
    /// at `at`, that reached `reached`.
    ///
    /// Every member about the TEMPLATE is read off the stored record — the id it was
    /// minted with, the digest of the content stored under it and its two dates — so the
    /// event cannot report a template the API does not report; the repositories are read
    /// off the stored repositories ([`ReachedRepository`]). A change that reached no
    /// repository (a template created, or one no repository holds) carries an EMPTY
    /// `repositories` map and no `resources`, which is what the change is about.
    pub fn of(
        template: &ApprovalRuleTemplateRecord,
        event: &'static str,
        caller_user_arn: &str,
        region: &str,
        reached: &[ReachedRepository],
        at: SystemTime,
    ) -> Self {
        let mut detail = ::serde_json::Map::new();
        let mut put = |member: &str, value: &str| {
            detail.insert(
                member.to_string(),
                ::serde_json::Value::String(value.to_string()),
            );
        };
        put("event", event);
        put("callerUserArn", caller_user_arn);
        put("approvalRuleTemplateName", &template.name);
        put("approvalRuleTemplateId", &template.template_id);
        // The digest of the content STORED under the template, which is the value
        // `ruleContentSha256` reports for it: one reading of the content for the API and
        // the event alike.
        put(
            "approvalRuleTemplateContentSha256",
            &content_sha256(&template.content),
        );
        put("creationDate", &template_event_date(template.creation_date));
        put(
            "lastModifiedDate",
            &template_event_date(template.last_modified_date),
        );
        detail.insert(
            "repositories".to_string(),
            ::serde_json::Value::Object(
                reached
                    .iter()
                    .map(|repository| {
                        (
                            repository.name.clone(),
                            ::serde_json::Value::String(repository.repository_id.clone()),
                        )
                    })
                    .collect(),
            ),
        );
        Self {
            region: region.to_string(),
            resources: reached
                .iter()
                .map(|repository| repository.arn.clone())
                .collect(),
            at: to_date_time(at).to_millis().unwrap_or_default(),
            detail: ::serde_json::Value::Object(detail),
        }
    }

    /// This change as the envelope the default bus is given: the rendered `detail`,
    /// published under the one `detail-type` a template's changes are carried by.
    #[must_use = "a change this service accepted is published onto the default event bus"]
    pub fn into_event(self) -> event_bus::PublishedEvent {
        event_bus::PublishedEvent {
            resources: self.resources,
            region: self.region,
            at: self.at,
            detail_type: APPROVAL_RULE_TEMPLATE_CHANGE_DETAIL_TYPE,
            detail: self.detail,
        }
    }

    /// Publish this change, on a task of its OWN, for a handler that still holds this
    /// service's store guard — the one handover an approval-rule-template operation
    /// makes, through the publication routine every kind of event this service publishes
    /// goes out by ([`event_bus::publish_all_detached`]).
    pub fn publish_detached(self, callback: &::smithy_server_runtime::EmbeddedEmulator) {
        event_bus::publish_all_detached(::std::vec![self.into_event()], callback);
    }
}

impl ComAmazonawsCodecommitCodecommit20150413State {
    /// The repositories `names` names, as a change to a template reports the
    /// repositories it reached.
    ///
    /// A name this store does not hold reached no repository, so it is left out rather
    /// than reported with an invented id: what the event names is what the store holds.
    #[must_use]
    pub fn reached_repositories<'a>(
        &self,
        names: impl IntoIterator<Item = &'a str>,
    ) -> Vec<ReachedRepository> {
        names
            .into_iter()
            .filter_map(|name| self.repositories.get(name))
            .map(ReachedRepository::of)
            .collect()
    }

    /// Every repository that HOLDS the template `template_name`, as a change to that
    /// template reports the repositories it reached.
    ///
    /// An association is held once, on the repository
    /// ([`Repository::associated_templates`]), so this is a scan of the repository map —
    /// the same stored associations `ListRepositoriesForApprovalRuleTemplate` reports,
    /// in the same name order.
    #[must_use]
    pub fn repositories_holding_template(&self, template_name: &str) -> Vec<ReachedRepository> {
        self.repositories
            .values()
            .filter(|repository| repository.associated_templates.contains(template_name))
            .map(ReachedRepository::of)
            .collect()
    }

    /// The envelope for one change to the template `template_name` names, or `None` when
    /// this store holds no such template — a change to a template that is not there is a
    /// call this service refused, and a refused call publishes nothing.
    ///
    /// The one way a handler that still holds the store guard renders what its write
    /// recorded, so no two of them can disagree about what a template's change publishes.
    #[must_use = "a change this service accepted is published onto the default event bus"]
    pub fn approval_rule_template_change(
        &self,
        template_name: &str,
        event: &'static str,
        caller_user_arn: &str,
        region: &str,
        reached: &[ReachedRepository],
        at: SystemTime,
    ) -> Option<ApprovalRuleTemplateChange> {
        let template = self.approval_rule_templates.get(template_name)?;
        Some(ApprovalRuleTemplateChange::of(
            template,
            event,
            caller_user_arn,
            region,
            reached,
            at,
        ))
    }
}
