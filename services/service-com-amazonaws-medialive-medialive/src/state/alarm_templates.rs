// SPDX-License-Identifier: CC0-1.0

//! The cloudwatch alarm TEMPLATE slice of this service's state.
//!
//! One file for the whole slice — the record, its bounds, its refusal, the
//! store's methods and the output projection — in the shape the
//! `alarm_template_groups` and `event_bridge_rule_templates` slices beside it
//! already use, so the slice can be read, and merged, on its own. The store
//! itself is the `alarm_templates` member of
//! [`ComAmazonawsMedialiveMedialiveState`] in the parent module, and the
//! per-region idempotency key is the parent's `template_group_token_key`, shared
//! with every monitor template resource.
//!
//! A template belongs to a cloudwatch alarm template GROUP: the create resolves
//! the request's `GroupIdentifier` ("Can be either be its id or current name")
//! against the group store and records the group's ID, so `GroupId` is read back
//! out of state rather than echoed from the request.

use std::collections::HashMap;
use std::time::SystemTime;

use super::{template_group_token_key, ComAmazonawsMedialiveMedialiveState};

/// The id the first cloudwatch alarm template of a process gets.
///
/// `CloudWatchAlarmTemplateSummary$Id` is "A cloudwatch alarm template's id. AWS
/// provided templates have ids that start with `aws-`" and targets
/// `__stringMin7Max11PatternAws097` — seven characters at minimum, eleven at
/// most, i.e. seven digits on their own or `aws-` plus seven digits. A template
/// this emulator mints is caller-created, never AWS-provided, so it gets the bare
/// seven-digit form, minted from a counter so the `BTreeMap` key order equals the
/// mint order. A range of its own keeps the id spaces of the service's resource
/// types apart, as the group and template ranges beside it do.
const FIRST_ALARM_TEMPLATE_ID: u64 = 2_000_000;

/// The most cloudwatch alarm templates this emulator stores, across every region
/// this process has served.
///
/// A ceiling on the whole store, not a per-region or per-account quota of AWS's:
/// it exists so a create loop cannot grow the emulator's heap without bound,
/// which is why the refusal it produces names no region.
/// `CreateCloudWatchAlarmTemplate` models `TooManyRequestsException`, which is
/// that refusal once the store is full.
pub const MAX_ALARM_TEMPLATES: usize = 100;

/// The most `RequestId` entries kept for `CreateCloudWatchAlarmTemplate`
/// idempotency — the same bound, for the same reason, as
/// [`super::MAX_IDEMPOTENCY_TOKENS`] on channels: a token is only useful while
/// the template it created can still be returned.
pub const MAX_ALARM_TEMPLATE_TOKENS: usize = MAX_ALARM_TEMPLATES;

/// The longest `MetricName` a template may carry, from its target shape
/// `__stringMax64` ("The name of the metric associated with the alarm").
pub const MAX_METRIC_NAME_LEN: usize = 64;

/// The bounds `Period` carries, from its target shape `__integerMin10Max86400`
/// ("The period, in seconds, over which the specified statistic is applied").
pub const MIN_ALARM_PERIOD_SECONDS: i32 = 10;
pub const MAX_ALARM_PERIOD_SECONDS: i32 = 86_400;

/// The minimum `EvaluationPeriods` and `DatapointsToAlarm` carry, from their
/// shared target shape `__integerMin1`: a template compares at least one period
/// and, when it names one at all, needs at least one breaching datapoint.
pub const MIN_ALARM_DATAPOINTS: i32 = 1;

/// The settings a request asks a cloudwatch alarm template to carry: the
/// members a create supplies in full and the members an update supplies in
/// part.
///
/// A member a request did not carry is `None` and asks for no setting, so it
/// breaks no rule — which is why a create fills in every member and an update
/// only the ones its request named.
#[derive(Debug, Clone, Copy, Default)]
pub struct AlarmTemplateSettings<'a> {
    pub name: Option<&'a str>,
    pub description: Option<&'a str>,
    /// The create's `@idempotencyToken` `RequestId`; an update has none.
    pub request_id: Option<&'a str>,
    pub metric_name: Option<&'a str>,
    pub comparison_operator: Option<&'a str>,
    pub statistic: Option<&'a str>,
    pub target_resource_type: Option<&'a str>,
    pub treat_missing_data: Option<&'a str>,
    pub period: Option<i32>,
    pub evaluation_periods: Option<i32>,
    pub datapoints_to_alarm: Option<i32>,
    pub threshold: Option<f64>,
}

/// Check the settings a request asks a cloudwatch alarm template to carry,
/// answering the message the refusal carries.
///
/// ONE copy of that rule set for every operation that writes a template's
/// settings (`CreateCloudWatchAlarmTemplate` and
/// `UpdateCloudWatchAlarmTemplate`), which name the same members of the same
/// resource and document them identically, so the length bounds, the closed
/// enum sets, the numeric ranges, the finite threshold and the refusal wording
/// cannot drift apart between them; the handler's job is only to carry the
/// message in its own modelled client error. Every setting is checked before
/// the caller writes anything, so a refused request leaves a stored template as
/// it was.
///
/// Each rule is the shared one the whole service states: the length bounds the
/// members' target shapes name (`__stringMin1Max255PatternS` for `Name`,
/// `__stringMin0Max1024` for `Description`, `__stringMin1Max256PatternS` for
/// `RequestId`, `__stringMax64` for `MetricName`), the four closed enum
/// catalogs the model declares, and the ranges `__integerMin10Max86400`
/// (`Period`) and `__integerMin1` (`EvaluationPeriods`, `DatapointsToAlarm`)
/// name. The modelled constraints are refused before a handler runs where the
/// model declares them; these checks are what makes the bounds hold either way.
pub fn check_alarm_template_settings(settings: &AlarmTemplateSettings<'_>) -> Result<(), String> {
    super::bounded_length("name", settings.name, 1, super::MAX_RESOURCE_NAME_LEN)?;
    super::bounded_length(
        "description",
        settings.description,
        0,
        super::MAX_RESOURCE_DESCRIPTION_LEN,
    )?;
    super::bounded_length("requestId", settings.request_id, 1, super::MAX_REQUEST_ID_LEN)?;
    super::bounded_length("metricName", settings.metric_name, 0, MAX_METRIC_NAME_LEN)?;

    // Each of the four enum members is a CLOSED set ("The comparison operator
    // used to compare the specified statistic and the threshold", "The
    // statistic to apply to the alarm's metric data", "The resource type this
    // template should dynamically generate cloudwatch metric alarms for",
    // "Specifies how missing data points are treated"), so a value outside its
    // catalog names nothing the service can evaluate. The catalogs are the
    // model's own, generated into `crate::ops::types`.
    for (member, values, value) in [
        (
            "comparisonOperator",
            crate::ops::types::CLOUD_WATCH_ALARM_TEMPLATE_COMPARISON_OPERATOR_VALUES,
            settings.comparison_operator,
        ),
        (
            "statistic",
            crate::ops::types::CLOUD_WATCH_ALARM_TEMPLATE_STATISTIC_VALUES,
            settings.statistic,
        ),
        (
            "targetResourceType",
            crate::ops::types::CLOUD_WATCH_ALARM_TEMPLATE_TARGET_RESOURCE_TYPE_VALUES,
            settings.target_resource_type,
        ),
        (
            "treatMissingData",
            crate::ops::types::CLOUD_WATCH_ALARM_TEMPLATE_TREAT_MISSING_DATA_VALUES,
            settings.treat_missing_data,
        ),
    ] {
        super::one_of(member, values, value)?;
    }

    super::bounded_integer(
        "period",
        settings.period,
        MIN_ALARM_PERIOD_SECONDS,
        MAX_ALARM_PERIOD_SECONDS,
    )?;
    super::bounded_integer(
        "evaluationPeriods",
        settings.evaluation_periods,
        MIN_ALARM_DATAPOINTS,
        i32::MAX,
    )?;
    super::bounded_integer(
        "datapointsToAlarm",
        settings.datapoints_to_alarm,
        MIN_ALARM_DATAPOINTS,
        i32::MAX,
    )?;

    // `Threshold` is a `__double` with no modelled bound, but a value that is
    // not a real number is no threshold to compare a statistic against.
    if let Some(threshold) = settings.threshold {
        if !threshold.is_finite() {
            return Err(format!(
                "threshold must be a finite number, but was {threshold}"
            ));
        }
    }

    Ok(())
}

/// Why [`ComAmazonawsMedialiveMedialiveState::insert_alarm_template`] stored
/// nothing. Each variant is one modelled refusal of
/// `CreateCloudWatchAlarmTemplate`.
#[derive(Debug)]
pub enum AlarmTemplateRefusal {
    /// No cloudwatch alarm template group in the request's region has that id or
    /// name, so there is no group to create the template in. Carries the
    /// identifier that resolved to nothing.
    GroupNotFound { identifier: String },
    /// A template in the same region already carries that name, which `Name` is
    /// documented to make unique there. Carries the name asked for and the id of
    /// the template that holds it.
    NameTaken { id: String, name: String },
    /// The store already holds [`MAX_ALARM_TEMPLATES`] templates.
    StoreFull,
}

/// Why [`ComAmazonawsMedialiveMedialiveState::update_alarm_template`] changed
/// nothing. Each variant is one modelled refusal of
/// `UpdateCloudWatchAlarmTemplate`.
#[derive(Debug)]
pub enum AlarmTemplateUpdateRefusal {
    /// No template in the request's region has that id or name, so there is no
    /// template to change. Carries the identifier that resolved to nothing.
    NotFound { identifier: String },
    /// No cloudwatch alarm template group in the request's region has that id or
    /// name, so there is no group to move the template into. Carries the
    /// identifier that resolved to nothing.
    GroupNotFound { identifier: String },
    /// Another template in the same region already carries the name asked for,
    /// which `Name` is documented to make unique there. Carries the name and the
    /// id of the template that holds it.
    NameTaken { id: String, name: String },
    /// The identifier names a template the SERVICE publishes
    /// ([`super::managed_monitor_templates`]) rather than one the account
    /// created, so none of its settings are the account's to change. Carries the
    /// identifier the request named.
    Published { identifier: String },
}

/// What one update asks the store to change: a member the request carried is
/// `Some` and replaces the stored one, a member it omitted is `None` and leaves
/// that setting as it was.
#[derive(Debug, Clone, Default)]
pub struct CloudWatchAlarmTemplateChanges {
    /// The identifier of the group to move the template into ("Can be either be
    /// its id or current name"), resolved to a group id before anything is
    /// written.
    pub group_identifier: Option<String>,
    pub name: Option<String>,
    pub description: Option<String>,
    pub comparison_operator: Option<String>,
    pub datapoints_to_alarm: Option<i32>,
    pub evaluation_periods: Option<i32>,
    pub metric_name: Option<String>,
    pub period: Option<i32>,
    pub statistic: Option<String>,
    pub target_resource_type: Option<String>,
    pub threshold: Option<f64>,
    pub treat_missing_data: Option<String>,
}

/// One created cloudwatch alarm template, as `CreateCloudWatchAlarmTemplate`
/// stored it.
///
/// Every member the request supplied is kept verbatim; the group's NAME is not,
/// because the template records the group's ID, so renaming the group cannot
/// leave the template pointing at a name nothing holds.
#[derive(Debug, Clone)]
pub struct CloudWatchAlarmTemplateRecord {
    pub id: String,
    pub arn: String,
    /// The region the creating request was signed for. A template belongs to one
    /// region: `Name` is documented as unique "within the scope of a resource
    /// type in a specific region", and a template is only visible to requests
    /// signed for the region that created it.
    pub region: String,
    /// The id of the group this template was created in, resolved from the
    /// request's `GroupIdentifier`.
    pub group_id: String,
    pub name: String,
    pub description: Option<String>,
    /// The `CloudWatchAlarmTemplateComparisonOperator` the request supplied (the
    /// handler refuses any value the model does not declare).
    pub comparison_operator: String,
    /// The M of the template's "M out of N" alarm — "The number of datapoints
    /// within the evaluation period that must be breaching to trigger the
    /// alarm". Always set once the template exists: a create that supplies no M
    /// is stored with the `evaluation_periods` N it did supply (see
    /// `insert_alarm_template`), so the setting is readable for the whole
    /// lifetime of the resource. `Option` only because the member is optional on
    /// the wire; every path that writes a record fills it in.
    pub datapoints_to_alarm: Option<i32>,
    pub evaluation_periods: i32,
    pub metric_name: String,
    pub period: i32,
    /// The `CloudWatchAlarmTemplateStatistic` the request supplied.
    pub statistic: String,
    /// The `CloudWatchAlarmTemplateTargetResourceType` the request supplied.
    pub target_resource_type: String,
    pub threshold: f64,
    /// The `CloudWatchAlarmTemplateTreatMissingData` the request supplied.
    pub treat_missing_data: String,
    pub tags: HashMap<String, String>,
    pub created_at: SystemTime,
    pub modified_at: SystemTime,
}

/// What one create asks the store to record, so the insert below takes one
/// argument rather than a dozen positional ones.
#[derive(Debug, Clone, Default)]
pub struct NewCloudWatchAlarmTemplate {
    pub name: String,
    pub description: Option<String>,
    pub comparison_operator: String,
    pub datapoints_to_alarm: Option<i32>,
    pub evaluation_periods: i32,
    pub metric_name: String,
    pub period: i32,
    pub statistic: String,
    pub target_resource_type: String,
    pub threshold: f64,
    pub treat_missing_data: String,
    pub tags: HashMap<String, String>,
}

impl ComAmazonawsMedialiveMedialiveState {
    /// The next cloudwatch alarm template id: seven decimal digits, which is the
    /// bare (not AWS-provided) form of `__stringMin7Max11PatternAws097`.
    fn mint_alarm_template_id(&mut self) -> String {
        (FIRST_ALARM_TEMPLATE_ID + self.mints.next(|mints| &mut mints.alarm_template)).to_string()
    }

    /// Store a cloudwatch alarm template in `region`, inside the group
    /// `group_identifier` names, and answer its minted id — or refuse.
    ///
    /// The group resolution, the name-uniqueness rule, the store's cap, the mint
    /// and the insert live together here, so a handler cannot check one of them
    /// and write past another; the handler's job is only to turn an
    /// [`AlarmTemplateRefusal`] into the operation's own modelled error.
    pub fn insert_alarm_template(
        &mut self,
        region: &str,
        group_identifier: &str,
        template: NewCloudWatchAlarmTemplate,
        now: SystemTime,
    ) -> Result<String, AlarmTemplateRefusal> {
        let Some(group) = self.alarm_template_group(region, group_identifier) else {
            return Err(AlarmTemplateRefusal::GroupNotFound {
                identifier: group_identifier.to_string(),
            });
        };
        let group_id = group.id.clone();

        if let Some(taken) = self.alarm_template_named(region, &template.name) {
            return Err(AlarmTemplateRefusal::NameTaken {
                id: taken.id.clone(),
                name: template.name,
            });
        }
        if self.account_alarm_templates() >= MAX_ALARM_TEMPLATES {
            return Err(AlarmTemplateRefusal::StoreFull);
        }

        let id = self.mint_alarm_template_id();
        let arn = ::engine::emulator_arn(
            "medialive",
            region,
            &format!("cloudwatch-alarm-template:{id}"),
        );
        // `DatapointsToAlarm` is the M of an "M out of N" alarm ("The number of
        // datapoints WITHIN the evaluation period that must be breaching to
        // trigger the alarm") and `EvaluationPeriods` is its N ("The number of
        // periods over which data is compared to the specified threshold"). A
        // create that names no M asks for no M-of-N relaxation, which is the
        // alarm that trips when every evaluated period breaches — M = N — so the
        // stored template carries that count rather than nothing, and every
        // operation that reports the template reads the setting back.
        let datapoints_to_alarm = template
            .datapoints_to_alarm
            .unwrap_or(template.evaluation_periods);
        // A template is ready the moment it exists — the model gives it no status
        // member and no transient state — so the clock owes it no transition, and
        // nothing has modified it since it was created.
        self.alarm_templates.insert(
            id.clone(),
            CloudWatchAlarmTemplateRecord {
                id: id.clone(),
                arn,
                region: region.to_string(),
                group_id,
                name: template.name,
                description: template.description,
                comparison_operator: template.comparison_operator,
                datapoints_to_alarm: Some(datapoints_to_alarm),
                evaluation_periods: template.evaluation_periods,
                metric_name: template.metric_name,
                period: template.period,
                statistic: template.statistic,
                target_resource_type: template.target_resource_type,
                threshold: template.threshold,
                treat_missing_data: template.treat_missing_data,
                tags: template.tags,
                created_at: now,
                modified_at: now,
            },
        );
        Ok(id)
    }

    /// Apply `changes` to the cloudwatch alarm template `identifier` names in
    /// `region` and answer its id — or refuse, changing nothing.
    ///
    /// "Updates the specified cloudwatch alarm template": a member `changes`
    /// carries replaces the stored one and a member it omits leaves that setting
    /// as it was, so an update is a partial write rather than a replacement of
    /// the whole record. The id, the ARN, the region, the tags and `CreatedAt`
    /// are the template's identity and are never rewritten; `ModifiedAt` moves
    /// to `now` because this call is what modified it.
    ///
    /// `DatapointsToAlarm` is a partial write like every other member, which
    /// makes the M the create settled a STICKY setting of the template: an update
    /// that moves `EvaluationPeriods` alone changes N and leaves M where it was,
    /// whether the create named that M or [`Self::insert_alarm_template`] implied
    /// it from the N of the day. Nothing recomputes M per call, because a request
    /// that names no M asks for no change to it.
    ///
    /// The identifier resolution, the group resolution, the name-uniqueness rule
    /// and the write live together here, so a handler cannot check one of them
    /// and write past another; the handler's job is only to turn an
    /// [`AlarmTemplateUpdateRefusal`] into the operation's own modelled error.
    pub fn update_alarm_template(
        &mut self,
        region: &str,
        identifier: &str,
        changes: CloudWatchAlarmTemplateChanges,
        now: SystemTime,
    ) -> Result<String, AlarmTemplateUpdateRefusal> {
        let Some(template) = self.alarm_template(region, identifier) else {
            return Err(AlarmTemplateUpdateRefusal::NotFound {
                identifier: identifier.to_string(),
            });
        };
        let id = template.id.clone();
        // A template the SERVICE publishes ([`super::managed_monitor_templates`])
        // is not the account's resource, so no member of it is the account's to
        // change; refused before anything is resolved or written.
        if super::is_published_id(&id) {
            return Err(AlarmTemplateUpdateRefusal::Published {
                identifier: identifier.to_string(),
            });
        }

        // A `GroupIdentifier` is resolved against the groups of the request's
        // region, exactly as the create resolves it, so the stored `GroupId` is
        // a group that exists rather than whatever the request spelled.
        let group_id = match changes.group_identifier.as_deref() {
            Some(group_identifier) => {
                let Some(group) = self.alarm_template_group(region, group_identifier) else {
                    return Err(AlarmTemplateUpdateRefusal::GroupNotFound {
                        identifier: group_identifier.to_string(),
                    });
                };
                Some(group.id.clone())
            }
            None => None,
        };

        // A rename collides only with ANOTHER template: a request that renames a
        // template to the name it already carries asks for no change and is not
        // a conflict.
        if let Some(name) = changes.name.as_deref() {
            if let Some(taken) = self
                .alarm_template_named(region, name)
                .filter(|taken| taken.id != id)
            {
                return Err(AlarmTemplateUpdateRefusal::NameTaken {
                    id: taken.id.clone(),
                    name: name.to_string(),
                });
            }
        }

        let Some(template) = self.alarm_templates.get_mut(&id) else {
            return Err(AlarmTemplateUpdateRefusal::NotFound {
                identifier: identifier.to_string(),
            });
        };
        if let Some(group_id) = group_id {
            template.group_id = group_id;
        }
        if let Some(name) = changes.name {
            template.name = name;
        }
        if let Some(description) = changes.description {
            template.description = Some(description);
        }
        if let Some(comparison_operator) = changes.comparison_operator {
            template.comparison_operator = comparison_operator;
        }
        if let Some(datapoints_to_alarm) = changes.datapoints_to_alarm {
            template.datapoints_to_alarm = Some(datapoints_to_alarm);
        }
        if let Some(evaluation_periods) = changes.evaluation_periods {
            template.evaluation_periods = evaluation_periods;
        }
        if let Some(metric_name) = changes.metric_name {
            template.metric_name = metric_name;
        }
        if let Some(period) = changes.period {
            template.period = period;
        }
        if let Some(statistic) = changes.statistic {
            template.statistic = statistic;
        }
        if let Some(target_resource_type) = changes.target_resource_type {
            template.target_resource_type = target_resource_type;
        }
        if let Some(threshold) = changes.threshold {
            template.threshold = threshold;
        }
        if let Some(treat_missing_data) = changes.treat_missing_data {
            template.treat_missing_data = treat_missing_data;
        }
        template.modified_at = now;
        Ok(id)
    }

    /// How many of the stored templates this ACCOUNT created — what
    /// [`MAX_ALARM_TEMPLATES`] bounds, for the reason the group store's own
    /// count states: the templates the SERVICE publishes are seeded into the
    /// same store and no create brought them there.
    fn account_alarm_templates(&self) -> usize {
        self.alarm_templates
            .keys()
            .filter(|id| !super::is_published_id(id))
            .count()
    }

    /// The template `identifier` names in `region`, resolving it as the
    /// template's id or its current name — the two forms
    /// `GetCloudWatchAlarmTemplateRequest$Identifier` documents ("Can be either
    /// be its id or current name"). Templates in other regions are not visible: a
    /// template belongs to the region it was created in.
    pub fn alarm_template(
        &self,
        region: &str,
        identifier: &str,
    ) -> Option<&CloudWatchAlarmTemplateRecord> {
        self.alarm_templates
            .get(identifier)
            .filter(|template| template.region == region)
            .or_else(|| self.alarm_template_named(region, identifier))
    }

    /// The template called `name` in `region`, if one exists. `Name` is
    /// documented as unique "within the scope of a resource type in a specific
    /// region", so at most one template answers — whichever group holds it, since
    /// the scope the documentation names is the resource type in the region, not
    /// one group of it.
    fn alarm_template_named(
        &self,
        region: &str,
        name: &str,
    ) -> Option<&CloudWatchAlarmTemplateRecord> {
        self.alarm_templates
            .values()
            .find(|template| template.region == region && template.name == name)
    }

    /// The cloudwatch alarm templates stored in `region`, in the two parts a
    /// listing reports them in ([`super::ListingParts`]: the catalog the SERVICE
    /// publishes, and the account's own from the resume point a `NextToken`
    /// named), each in id order.
    ///
    /// The store itself is private, so this is how a listing reads it: a scan
    /// from the resume point in id order, which is why a token naming a template
    /// deleted since the previous page resumes at the next surviving id instead
    /// of failing. Templates of other regions are invisible, for the reason
    /// [`Self::alarm_template`] states.
    pub fn alarm_templates_in<'a>(
        &'a self,
        region: &'a str,
        start: Option<&'a str>,
    ) -> super::ListingParts<'a, CloudWatchAlarmTemplateRecord> {
        super::listing_parts(
            self.alarm_templates
                .values()
                .filter(move |template| template.region == region),
            |template: &'a CloudWatchAlarmTemplateRecord| template.id.as_str(),
            start,
        )
    }

    /// The ids of the templates stored in the cloudwatch alarm template group
    /// `group_id` — the templates `DeleteCloudWatchAlarmTemplateGroup` documents
    /// must be "moved to another group or deleted" before the group goes.
    ///
    /// Derived from the templates that exist, which is also what
    /// `CloudWatchAlarmTemplateGroupSummary$TemplateCount` ("The number of
    /// templates in a group") is read from: a group carries no list of its own.
    pub fn alarm_template_ids_in_group(&self, group_id: &str) -> Vec<String> {
        self.alarm_templates
            .values()
            .filter(|template| template.group_id == group_id)
            .map(|template| template.id.clone())
            .collect()
    }

    /// Remove the cloudwatch alarm template `identifier` names in `region`,
    /// answering the record that was removed, or `None` when no template in that
    /// region answers to it.
    ///
    /// `DeleteCloudWatchAlarmTemplate` is documented "Deletes a cloudwatch alarm
    /// template", with no precondition of its own — hence no refusal type, as on
    /// the eventbridge rule template beside it: a template that exists in the
    /// request's region goes, and the miss is the only thing a handler has to
    /// refuse. Once it is gone every later read of either of its identifiers
    /// misses, its name is free again and the group that held it no longer counts
    /// it — which is what releases the membership
    /// `DeleteCloudWatchAlarmTemplateGroup` refuses a non-empty group over, since
    /// that count is derived from the templates that exist
    /// ([`Self::alarm_template_ids_in_group`]), so an emptied group becomes
    /// deletable.
    pub fn delete_alarm_template(
        &mut self,
        region: &str,
        identifier: &str,
    ) -> Result<CloudWatchAlarmTemplateRecord, super::PublishedWriteRefusal> {
        let id = self
            .alarm_template(region, identifier)
            .ok_or(super::PublishedWriteRefusal::NotFound)?
            .id
            .clone();
        // Published templates are the service's, for the reason
        // [`Self::update_alarm_template`] states.
        if super::is_published_id(&id) {
            return Err(super::PublishedWriteRefusal::Published);
        }
        let removed = self
            .alarm_templates
            .remove(&id)
            .ok_or(super::PublishedWriteRefusal::NotFound)?;
        // A token never outlives the resource it minted, so a retried create
        // cannot resurrect a deleted template.
        self.alarm_template_tokens.forget(&id);
        Ok(removed)
    }

    /// Record `token`, as presented in `region`, as having created the template
    /// `template_id`, evicting the oldest token first if that would push the map
    /// past [`MAX_ALARM_TEMPLATE_TOKENS`].
    pub fn record_alarm_template_token(&mut self, region: &str, token: &str, template_id: &str) {
        self.alarm_template_tokens.record(
            template_group_token_key(region, token),
            template_id,
            MAX_ALARM_TEMPLATE_TOKENS,
        );
    }

    /// The template a `RequestId` presented in `region` created, if that template
    /// still exists and belongs to that region.
    ///
    /// The region is part of the key AND re-checked on the record, so a token can
    /// only ever surface a template of the region the request was signed for.
    pub fn alarm_template_for_token(
        &self,
        region: &str,
        request_id: &str,
    ) -> Option<&CloudWatchAlarmTemplateRecord> {
        let id = self
            .alarm_template_tokens
            .created(&template_group_token_key(region, request_id))?;
        self.alarm_templates
            .get(id)
            .filter(|template| template.region == region)
    }
}

/// Project a stored [`CloudWatchAlarmTemplateRecord`] onto one of the
/// structurally identical per-operation template output shapes
/// (`CreateCloudWatchAlarmTemplateOutput`, `GetCloudWatchAlarmTemplateOutput`
/// and `UpdateCloudWatchAlarmTemplateOutput`).
///
/// One macro rather than a hand-written copy per operation, so a create and the
/// read that follows it cannot report the same stored template differently.
///
/// `Tags` reports the template's tag set WHATEVER it holds — an untagged template
/// reports the empty map, not an absent member — for the reason the shared
/// `template_group_output` states: the member is modelled as a `TagMap`, zero
/// tags is an empty map rather than an unknown one, and this service's other
/// resources already report it that way. `DatapointsToAlarm` is reported the same
/// way, because the store always holds one (`insert_alarm_template` fills a
/// create that named no M with its N). `Description` keeps its own rule: it is
/// optional on the request and nothing implies a description, so a template
/// created without one reports it absent rather than inventing a value.
macro_rules! alarm_template_output {
    ($out:ident, $template:expr) => {{
        let template: &$crate::state::CloudWatchAlarmTemplateRecord = $template;
        $out {
            arn: Some(template.arn.clone()),
            comparison_operator: Some(template.comparison_operator.clone()),
            created_at: Some(::aws_smithy_types::DateTime::from(template.created_at)),
            datapoints_to_alarm: template.datapoints_to_alarm,
            description: template.description.clone(),
            evaluation_periods: Some(template.evaluation_periods),
            group_id: Some(template.group_id.clone()),
            id: Some(template.id.clone()),
            metric_name: Some(template.metric_name.clone()),
            modified_at: Some(::aws_smithy_types::DateTime::from(template.modified_at)),
            name: Some(template.name.clone()),
            period: Some(template.period),
            statistic: Some(template.statistic.clone()),
            tags: Some(template.tags.clone()),
            target_resource_type: Some(template.target_resource_type.clone()),
            threshold: Some(template.threshold),
            treat_missing_data: Some(template.treat_missing_data.clone()),
        }
    }};
}

pub(crate) use alarm_template_output;

/// Project a stored [`CloudWatchAlarmTemplateRecord`] onto the
/// `CloudWatchAlarmTemplateSummary` a listing reports.
///
/// The summary is the same stored template the flat shape above reports, read
/// through the list shape: `CloudWatchAlarmTemplateSummary` declares exactly the
/// members that shape declares, so every one of them carries the stored value
/// and a listing cannot disagree with the `GetCloudWatchAlarmTemplate` beside it
/// about one template. `Tags` and `DatapointsToAlarm` keep the rules the flat
/// shape states, and `Description` stays absent on a template created without
/// one.
pub fn alarm_template_summary(
    template: &CloudWatchAlarmTemplateRecord,
) -> crate::ops::types::CloudWatchAlarmTemplateSummary {
    crate::ops::types::CloudWatchAlarmTemplateSummary {
        arn: template.arn.clone(),
        comparison_operator: template.comparison_operator.clone(),
        created_at: ::aws_smithy_types::DateTime::from(template.created_at),
        datapoints_to_alarm: template.datapoints_to_alarm,
        description: template.description.clone(),
        evaluation_periods: template.evaluation_periods,
        group_id: template.group_id.clone(),
        id: template.id.clone(),
        metric_name: template.metric_name.clone(),
        modified_at: Some(::aws_smithy_types::DateTime::from(template.modified_at)),
        name: template.name.clone(),
        period: template.period,
        statistic: template.statistic.clone(),
        tags: Some(template.tags.clone()),
        target_resource_type: template.target_resource_type.clone(),
        threshold: template.threshold,
        treat_missing_data: template.treat_missing_data.clone(),
    }
}

/// The provenance a monitor-template listing's `Scope` filter narrows to.
///
/// `Scope` is documented "Represents the scope of a resource, with options for
/// all scopes, AWS provided resources, or local resources"
/// (`smithy_query(query="doc", shape="ListCloudWatchAlarmTemplatesRequest",
/// member="Scope")`). The member targets `__string` rather than an enum, so the
/// model constrains nothing and the service is what reads the three options the
/// documentation names — hence [`VALUES`], the one list of the options, which
/// both the refusal's wording and the filter read. Because the model fixes no
/// spelling, [`parse`] matches an option by its word WITHOUT regard to case, so
/// only a value that names none of the three options at all is refused.
///
/// What tells the two provenances apart is the id: `CloudWatchAlarmTemplateSummary$Id`
/// documents that "AWS provided templates have ids that start with `aws-`", so a
/// resource whose id carries that prefix is AWS-provided and every other one is
/// local to the account. Nothing here invents an AWS-provided resource: a
/// template this emulator mints is caller-created, so the AWS scope reports the
/// AWS-provided templates the store holds, which is none until one is stored.
pub mod template_scope {
    /// Every scope: the filter narrows nothing.
    pub const ALL: &str = "ALL";
    /// The AWS-provided resources only.
    pub const AWS: &str = "AWS";
    /// The resources local to this account only.
    pub const LOCAL: &str = "LOCAL";

    /// Every option the member documents, in the order it documents them.
    pub const VALUES: [&str; 3] = [ALL, AWS, LOCAL];

    /// The prefix an AWS-provided monitor template or template group carries on
    /// its id.
    pub const AWS_PROVIDED_ID_PREFIX: &str = "aws-";

    /// The option `scope` names, or `None` when it names none of them.
    pub fn parse(scope: &str) -> Option<&'static str> {
        VALUES
            .into_iter()
            .find(|option| option.eq_ignore_ascii_case(scope))
    }

    /// Whether `scope` admits the resource whose id is `id`.
    pub fn admits(scope: &str, id: &str) -> bool {
        let aws_provided = id.starts_with(AWS_PROVIDED_ID_PREFIX);
        match scope {
            AWS => aws_provided,
            LOCAL => !aws_provided,
            _ => true,
        }
    }
}
