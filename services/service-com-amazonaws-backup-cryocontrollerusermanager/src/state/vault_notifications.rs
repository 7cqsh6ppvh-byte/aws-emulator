// SPDX-License-Identifier: CC0-1.0

//! The event notifications a backup vault is configured to publish.
//!
//! # The rule this module implements
//!
//! A vault's notification configuration is a STORED member of the vault, as its
//! resource policy is ([`super::BackupVault::access_policy`]): the call that
//! turns notifications on stores the topic and the events on the named vault,
//! the read reports them from that same stored vault, and the delete clears the
//! member — so the configuration a client attaches is the configuration the
//! vault carries, and nothing else can disagree with it.
//!
//! A vault carries at most ONE such configuration, so a later write replaces
//! the one before it rather than adding to it, and a vault carrying none has
//! none to report: the read refuses that vault, because there is no
//! configuration for it to answer with.
//!
//! One part of a configuration belongs to ONE vault type: the file-level error
//! reports delivered to an S3 bucket are "supported only for local backup
//! vaults" (model doc for `PutBackupVaultNotificationsInput$ReportsInS3`), so a
//! write that states them for a vault of any other type is refused as a member
//! value this service cannot accept, and no vault but a local one ever carries
//! them — which is why the read reports the block "only for local backup vaults
//! that have reports configured".

use super::ReportsInS3Configuration;
use super::ResourceNotFoundException;

/// The notification configuration a vault carries: the topic a vault's events
/// are published to, and which of its events are published at all.
///
/// Both members are kept exactly as the write stated them — the topic it named
/// and the events it listed, in that order — because neither has a part this
/// service fills in, so the read reports what was stored.
#[derive(Debug, Clone)]
pub struct VaultNotifications {
    /// "The Amazon Resource Name (ARN) that specifies the topic for a backup
    /// vault's events" (model doc for `PutBackupVaultNotificationsInput$SNSTopicArn`).
    pub sns_topic_arn: String,
    /// "An array of events that indicate the status of jobs to back up
    /// resources to the backup vault" (model doc for
    /// `PutBackupVaultNotificationsInput$BackupVaultEvents`), each one a token of
    /// the model's `BackupVaultEvent` enum — which the framework's boundary
    /// validator has already held every entry to by the time one is stored.
    pub events: Vec<String>,
    /// Where the file-level error reports for this vault's jobs are delivered,
    /// when the write that stored this configuration stated it. `None` for a
    /// configuration that stated none, and for every vault that is not a local
    /// backup vault, the only type the member is accepted for.
    pub reports_in_s3: Option<ReportsInS3Configuration>,
}

/// `Code` for "the vault named carries no notification configuration to
/// report" — the token of that error class, constant for the condition and
/// taken from no part of the request, as every other token of this service is
/// ([`super::ERROR_CODE_BACKUP_JOB_NOT_FOUND`]).
pub const ERROR_CODE_VAULT_NOTIFICATIONS_NOT_FOUND: &str = "ERROR_2106";

/// The sentence AWS states for that condition — FIXED text: it names no part of
/// the request, so the vault asked about does not appear in it, and it states
/// the class of the refusal rather than anything about the account's vaults.
/// Worded as the other not-found conditions of this service are
/// ([`super::MESSAGE_BACKUP_JOB_NOT_FOUND`]).
pub const MESSAGE_VAULT_NOTIFICATIONS_NOT_FOUND: &str =
    "Failed reading notifications from database for Backup vault";

/// The modelled refusal for a notifications read of a vault that carries no
/// configuration — see [`MESSAGE_VAULT_NOTIFICATIONS_NOT_FOUND`], with the
/// condition's own token, so a client branching on the body's `Code` reads the
/// token for this class rather than nothing.
pub fn vault_notifications_not_found() -> ResourceNotFoundException {
    ResourceNotFoundException {
        code: Some(ERROR_CODE_VAULT_NOTIFICATIONS_NOT_FOUND.to_string()),
        message: Some(MESSAGE_VAULT_NOTIFICATIONS_NOT_FOUND.to_string()),
        ..Default::default()
    }
}
