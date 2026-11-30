// SPDX-License-Identifier: CC0-1.0

//! A backup plan as this service stores it: its versions and the record that
//! holds them.
//!
//! Split out of `state.rs` so one file holds the plan's own concern — the
//! version a read projects, the record an update adds a version to, and the
//! comparison that decides whether an update restates the document in force.

use super::*;

/// ONE version of a backup plan: the body a create or an update was given,
/// plus the `VersionId` this service minted for it and the instant it was
/// stored.
///
/// A plan is identified by the ID this service mints, never by its body, so the
/// body is kept verbatim (with a `RuleId` added to each rule, which only the
/// service can mint) and every read projects it through [`Self::backup_plan`]
/// \u2014 one projection, so two readers of a version can never report two
/// different bodies.
#[derive(Debug, Clone)]
pub struct BackupPlanVersion {
    /// This version's id: "Unique, randomly generated, Unicode, UTF-8 encoded
    /// strings that are at most 1,024 bytes long. Version Ids cannot be edited"
    /// (model doc for `VersionId`), so a version keeps the id it was stored
    /// under and an update mints another for the version it adds.
    pub version_id: String,
    /// The plan's display name as this version carries it: a plan's body
    /// "includes a BackupPlanName and one or more sets of Rules" (model doc for
    /// `BackupPlanInput`), so a version states the name the plan had while it
    /// was the current one.
    pub name: String,
    /// The version's rules in the order the caller gave them, each carrying the
    /// `RuleId` this service minted for it.
    pub rules: Vec<BackupRule>,
    pub advanced_backup_settings: Vec<AdvancedBackupSetting>,
    pub scan_settings: Vec<ScanSetting>,
    /// When this version was stored: the instant the create or the update that
    /// made it was served.
    pub creation_date: SystemTime,
}

impl BackupPlanVersion {
    /// The plan body a read of this version reports. The ONE place a stored
    /// plan's wire body is computed.
    pub fn backup_plan(&self) -> BackupPlan {
        BackupPlan {
            backup_plan_name: self.name.clone(),
            rules: self.rules.clone(),
            advanced_backup_settings: self.advanced_backup_settings_view(),
            scan_settings: self.scan_settings_view(),
        }
    }

    /// `AdvancedBackupSettings` as a response reports it: "The list is populated
    /// only if the advanced option is set for the backup plan" (model doc), so a
    /// plan configured with none reports none rather than an empty list.
    pub fn advanced_backup_settings_view(&self) -> Option<Vec<AdvancedBackupSetting>> {
        (!self.advanced_backup_settings.is_empty()).then(|| self.advanced_backup_settings.clone())
    }

    /// `ScanSettings` as a response reports it, for the same reason as the
    /// settings above: a plan configured with no scanning reports none rather
    /// than an empty list.
    pub fn scan_settings_view(&self) -> Option<Vec<ScanSetting>> {
        (!self.scan_settings.is_empty()).then(|| self.scan_settings.clone())
    }

    /// Whether this stored version ALREADY carries the plan document `plan`
    /// states — so storing `plan` would add a version indistinguishable from
    /// this one.
    ///
    /// Compared on the STORED form of the document
    /// ([`stored_backup_rule`]), because that is the plan the service holds: a
    /// body that spells out a window, a time zone or an empty collection the
    /// service would have filled in itself states the same plan as one that
    /// leaves it out, so the two are the same document. The per-rule `RuleId`
    /// is the service's own name for a rule rather than part of the document,
    /// so a rule is compared under the id this version already gave it; the
    /// rules are matched in ORDER, since the order a plan lists its rules in is
    /// part of the document a read reports back.
    pub fn restates(&self, plan: &BackupPlanInput) -> bool {
        self.name == plan.backup_plan_name
            && self.advanced_backup_settings.as_slice()
                == plan
                    .advanced_backup_settings
                    .as_deref()
                    .unwrap_or_default()
            && self.scan_settings.as_slice()
                == plan.scan_settings.as_deref().unwrap_or_default()
            && self.rules.len() == plan.rules.len()
            && self
                .rules
                .iter()
                .zip(plan.rules.iter())
                .all(|(stored, stated)| {
                    stored_backup_rule(
                        stated.clone(),
                        stored.rule_id.clone().unwrap_or_default(),
                    ) == *stored
                })
    }
}

/// A backup plan as `CreateBackupPlan` stored it: the identifiers this service
/// minted for it, the account-level members an update leaves alone, and every
/// [`BackupPlanVersion`] of its body.
///
/// A plan is a VERSIONED resource: `UpdateBackupPlan` "updates the specified
/// backup plan. The new version is uniquely identified by its ID" (model doc),
/// so an update stores the body it was given as ANOTHER version of this same
/// plan \u2014 same plan id, same ARN \u2014 and the version it replaces is kept
/// readable by the id it was stored under.
#[derive(Debug, Clone)]
pub struct BackupPlanRecord {
    pub plan_id: String,
    pub arn: String,
    /// The plan's current version: the one a read that names no version
    /// answers from, and the one an update supersedes.
    pub current: BackupPlanVersion,
    /// The versions an update has superseded, oldest first. Bounded by
    /// [`MAX_BACKUP_PLAN_VERSIONS`].
    pub superseded: Vec<BackupPlanVersion>,
    pub creator_request_id: Option<String>,
    /// When the plan was deleted; `None` while the account still holds it.
    pub deletion_date: Option<SystemTime>,
    /// The last time one of this plan's rules ran. `None` until one does: this
    /// emulator starts a backup job only when a caller asks for one, so nothing
    /// has run a scheduled rule.
    pub last_execution_date: Option<SystemTime>,
    /// The tags `BackupPlanTags` assigned to the plan.
    pub tags: BTreeMap<String, String>,
}

impl BackupPlanRecord {
    /// Every version of this plan, oldest first \u2014 the superseded ones and then
    /// the current one. The ONE walk of a plan's history, so what a read of a
    /// version resolves and what a list of them reports cannot disagree.
    pub fn versions(&self) -> impl DoubleEndedIterator<Item = &BackupPlanVersion> {
        self.superseded
            .iter()
            .chain(::std::iter::once(&self.current))
    }

    /// The versions of this plan a read can still answer from.
    ///
    /// "Deleting a backup plan deletes the current version of a backup plan.
    /// Previous versions, if any, will still exist" (model doc for
    /// `DeleteBackupPlan`): recording a plan's deletion takes the version the
    /// plan held CURRENT out of what a read answers, and leaves every version an
    /// update superseded exactly where it was.
    pub fn readable_versions(&self) -> impl DoubleEndedIterator<Item = &BackupPlanVersion> {
        let deleted_version = self
            .deletion_date
            .is_some()
            .then_some(self.current.version_id.as_str());
        self.versions()
            .filter(move |version| Some(version.version_id.as_str()) != deleted_version)
    }

    /// The versions of this plan a read can still answer from, MOST RECENT
    /// FIRST: the version in force — the one a read that names no version
    /// answers from, so the only one carrying no deletion instant — and then
    /// every version an update superseded in descending recency.
    ///
    /// The order a version LISTING reports: a client reads the first member to
    /// discover the version a later read or update would act on, so the plan's
    /// live version leads the list and the history trails it newest-first. The
    /// walk is the same on every request, which is what lets a cursor over it
    /// resolve to the same position each time.
    pub fn readable_versions_newest_first(
        &self,
    ) -> impl DoubleEndedIterator<Item = &BackupPlanVersion> {
        self.readable_versions().rev()
    }

    /// The version stored under `version_id` a read can still answer from, if
    /// this plan holds one: a version an update superseded stays readable by its
    /// own id, while the version a recorded deletion took does not
    /// ([`Self::readable_versions`]).
    pub fn readable_version(&self, version_id: &str) -> Option<&BackupPlanVersion> {
        self.readable_versions()
            .find(|version| version.version_id == version_id)
    }

    /// Store `version` as this plan's current version, keeping the one it
    /// replaces readable. The ONE place a plan's history grows, so the bound on
    /// it holds however many updates a plan is given: once the plan holds
    /// [`MAX_BACKUP_PLAN_VERSIONS`], the oldest superseded version is forgotten
    /// \u2014 never the current one.
    pub fn supersede_current_version(&mut self, version: BackupPlanVersion) {
        let replaced = ::std::mem::replace(&mut self.current, version);
        self.superseded.push(replaced);
        let overflow = (self.superseded.len() + 1).saturating_sub(MAX_BACKUP_PLAN_VERSIONS);
        self.superseded.drain(..overflow);
    }

    /// The instant this plan stopped holding `version`, or `None` while it still
    /// holds it.
    ///
    /// `DeletionDate` is "the date and time a backup plan is deleted" of the
    /// PLAN AT A VERSION (the member `GetBackupPlanOutput` reports beside the
    /// version it answers from, and the one `BackupPlansListMember` carries for
    /// each version a plan's version list reports), and a plan stops holding a
    /// version in exactly two ways: an update stores another version in its
    /// place — the moment that successor was stored — or the plan's deletion is
    /// recorded, which takes the version it then held current ("Deleting a
    /// backup plan deletes the current version of a backup plan. Previous
    /// versions, if any, will still exist", model doc for `DeleteBackupPlan`).
    /// So the version in force carries no deletion date until the plan's own is
    /// recorded, and every version an update superseded carries the instant it
    /// was superseded.
    pub fn version_deletion_date(&self, version: &BackupPlanVersion) -> Option<SystemTime> {
        let mut held = self
            .versions()
            .skip_while(|held| held.version_id != version.version_id);
        match (held.next(), held.next()) {
            (Some(_), Some(successor)) => Some(successor.creation_date),
            (Some(_), None) => self.deletion_date,
            (None, _) => None,
        }
    }

    /// The ONE list projection of a stored plan AT one of its versions, so
    /// every operation that reports plans reports the same members of the same
    /// record: the identifiers and the account-level instants are the plan's
    /// own, while the name, the version id and the advanced settings are the
    /// ones that version carries.
    pub fn listed(&self, version: &BackupPlanVersion) -> BackupPlansListMember {
        BackupPlansListMember {
            backup_plan_arn: Some(self.arn.clone()),
            backup_plan_id: Some(self.plan_id.clone()),
            backup_plan_name: Some(version.name.clone()),
            version_id: Some(version.version_id.clone()),
            creation_date: Some(modelled_timestamp(version.creation_date)),
            deletion_date: self
                .version_deletion_date(version)
                .map(modelled_timestamp),
            last_execution_date: self
                .last_execution_date
                .map(modelled_timestamp),
            creator_request_id: self.creator_request_id.clone(),
            advanced_backup_settings: version.advanced_backup_settings_view(),
        }
    }
}
