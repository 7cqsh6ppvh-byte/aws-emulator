// SPDX-License-Identifier: CC0-1.0

//! The import side of this control plane: the upload ids `CreateUploadUrl` issues, the
//! archive each of them names, and the import jobs `StartImport` records.
//!
//! An import is started against an id this service ISSUED: `CreateUploadUrl` "gets a
//! pre-signed S3 write URL that you use to upload the zip archive when importing a bot or
//! a bot locale", and the `importId` it hands out with that URL is what `StartImport`
//! takes. So an issued id is a record of its own here ([`ImportUpload`]) from the call that
//! minted it, and an `importId` the store holds no such record for is an id this service
//! never issued (or no longer holds), which is what `StartImport` refuses as the resource
//! it cannot find ([`super::RESOURCE_NOT_FOUND_MESSAGE`]) before any state is written. The
//! archive itself is NOT held here: the address issued with the id is the object store's
//! own (see [`super::import_archive`]), so what an import reads is the object a caller
//! wrote there.
//!
//! Starting the import CONSUMES that issued id: the archive is read by the call that
//! records the job, so the job carries the outcome of that read from the instant it is
//! recorded, and the id then names the import job rather than an upload still waiting for
//! one.
//!
//! A recorded job starts [`IMPORT_STATUS_IN_PROGRESS`] and the terminal status the clock
//! owes is due [`IMPORT_SETTLES_AFTER`] later, materialised by the next read exactly as an
//! export's is (see [`super::exports`]): [`IMPORT_STATUS_COMPLETED`] for an import that was
//! applied, and [`IMPORT_STATUS_FAILED`], carrying the reasons, for one that was not.
//!
//! Both maps are BOUNDED. A job is kept for the window `ListImports` documents
//! ([`IMPORT_RETENTION`]) and an issued upload for the window its URL can be written
//! through ([`IMPORT_UPLOAD_RETENTION`]), so a caller cannot grow either past what it
//! asked for inside one window.

use super::*;

use crate::ops::types::{ImportResourceSpecification, ImportSummary};

/// `ImportStatus` members this crate names. The full modelled set is
/// `smithy_query(query="shape",shape="ImportStatus")`:
/// InProgress | Completed | Failed | Deleting. AWS documents this one as the status a
/// submitted import is in while Amazon Lex is still importing the archive.
pub const IMPORT_STATUS_IN_PROGRESS: &str = "InProgress";
/// See [`IMPORT_STATUS_IN_PROGRESS`]. The status of an import whose resource was created:
/// `DescribeImport` reports the imported resource on a job that reached it.
pub const IMPORT_STATUS_COMPLETED: &str = "Completed";
/// See [`IMPORT_STATUS_IN_PROGRESS`]. The modelled status of a job that did not import its
/// resource; `DescribeImport` documents `failureReasons` as carrying "one or more reasons
/// why the import could not be completed" for exactly this status.
pub const IMPORT_STATUS_FAILED: &str = "Failed";
/// See [`IMPORT_STATUS_IN_PROGRESS`]. The status a `DeleteImport` call puts the job it
/// removes into.
pub const IMPORT_STATUS_DELETING: &str = "Deleting";

/// Every member of the modelled `MergeStrategy` enum
/// (`smithy_query(query="shape",shape="MergeStrategy")`), which is what a refusal tells a
/// caller it may send instead.
pub const MERGE_STRATEGIES: [&str; 3] = ["Overwrite", "FailOnConflict", "Append"];

/// The merge strategy under which "existing resources are not overwritten and the import
/// fails" — the member of [`MERGE_STRATEGIES`] the modelled `mergeStrategy` documents that
/// sentence for.
pub const MERGE_STRATEGY_FAIL_ON_CONFLICT: &str = "FailOnConflict";
/// See [`MERGE_STRATEGY_FAIL_ON_CONFLICT`]: the strategy that replaces the resource the
/// archive is imported over.
pub const MERGE_STRATEGY_OVERWRITE: &str = "Overwrite";
/// See [`MERGE_STRATEGY_FAIL_ON_CONFLICT`]: the strategy that adds the archive's content to
/// what the resource already holds, which the modelled `mergeStrategy` admits for the
/// resources whose content is a LIST of items rather than a definition — a bot and a bot
/// locale are defined rather than accumulated, so an import of one under this strategy
/// names a strategy that resource has no meaning for.
pub const MERGE_STRATEGY_APPEND: &str = "Append";

/// What this service says when the `mergeStrategy` a request names is not one the resource
/// it is importing can be imported under.
///
/// The fixed text is `mergeStrategy is not a valid value for ` and the trailing `.`; the
/// only variable part is the strategy named, which is copied from the request. It is the
/// member name followed by the value, which is how this front door states a member whose
/// value it cannot apply.
pub fn merge_strategy_not_valid(merge_strategy: &str) -> String {
    format!("mergeStrategy is not a valid value for {merge_strategy}.")
}

/// How long after a start the `InProgress` -> terminal transition of an import falls due.///
/// AWS documents the transition but not its duration (`StartImport` answers while the
/// archive is being imported, and the job later reaches a terminal status
/// `DescribeImport` reports), so the span is CHOSEN, the same way and for the same reason
/// as [`EXPORT_SETTLES_AFTER`]: non-zero, so a caller that reads the import straight back
/// still observes `InProgress`, and short enough that a client polling for the terminal
/// status moves on quickly. Nothing sleeps for it — the due instant is stored and the
/// status is materialised by the next read, which is what the clock already owed.
pub const IMPORT_SETTLES_AFTER: Duration = Duration::from_secs(3);

/// How long an import is kept: `ListImports` documents it
/// (`smithy_query(query="doc",shape="ListImports")`) — "Imports are kept in the list for 7
/// days" — so the duration is the service's, not a chosen one.
///
/// Dropping an import once it is past that is what the clock already owes, so it is
/// materialised by the next call ([`ComAmazonawsLexmodelsv2Lexmodelbuildingservicev2State::drop_expired_imports`])
/// rather than slept for, and it is also what bounds the stored imports.
pub const IMPORT_RETENTION: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// How long an issued upload id is kept, which is how long the URL minted with it can be
/// written through and how long `StartImport` resolves it.
///
/// It is the expiry of the URL that id was issued with
/// ([`IMPORT_UPLOAD_URL_EXPIRY`]): past that instant no write the URL admits verifies any
/// more, so an id nothing was uploaded for cannot be used either, and holding the record
/// longer would only hold an archive nothing can reach. Dropping it is what the clock
/// already owes, materialised by the next call.
pub const IMPORT_UPLOAD_RETENTION: Duration = IMPORT_UPLOAD_URL_EXPIRY;

/// What this control plane says when a read of an IMPORT names a job it does not hold.
///
/// `DescribeImport` models `ResourceNotFoundException` with `httpError` 404
/// (`smithy_query(query="operation",operation="DescribeImport")`), and the sentence the
/// service states for an `importId` no import exists under is this one: fixed text in its
/// entirety, every word constant, with no part taken from the request or from state — the
/// id is not interpolated. It is the import read's own sentence rather than the crate-wide
/// [`super::RESOURCE_NOT_FOUND_MESSAGE`], which the bot-scoped reads state.
pub const IMPORT_NOT_FOUND_MESSAGE: &str =
    "Unable to describe the specified Resource because it couldn't be found";

/// An issued upload: the `importId` [`ComAmazonawsLexmodelsv2Lexmodelbuildingservicev2State::mint_import_id`]
/// handed out with a write URL.
///
/// The archive is not here: the URL issued with the id addresses the object store
/// ([`super::import_archive`]), so the bytes live where the caller's `PUT` put them and an
/// import reads them from there.
#[derive(Debug, Clone)]
pub struct ImportUpload {
    pub import_id: String,
    pub issued_at: SystemTime,
    /// The instant this issued id falls out of the window it is held for
    /// ([`IMPORT_UPLOAD_RETENTION`]).
    pub kept_until: Instant,
}

impl ImportUpload {
    /// The upload an issued id starts as: nothing written to it yet, kept for the window
    /// its URL verifies in.
    #[must_use]
    pub fn issued(import_id: String, now: SystemTime) -> Self {
        Self {
            import_id,
            issued_at: now,
            kept_until: Instant::now() + IMPORT_UPLOAD_RETENTION,
        }
    }

    /// Is this issued upload past the window it is held for?
    #[must_use]
    pub fn expired(&self, now: Instant) -> bool {
        now >= self.kept_until
    }
}

/// An import job, as `StartImport` recorded it and `DescribeImport` / `ListImports` read it
/// back.
#[derive(Debug, Clone)]
pub struct Import {
    pub import_id: String,
    /// The resource this job imports, exactly as the request specified it: one read reports
    /// it back, so what a caller asked for is what every later read states.
    pub resource_specification: ImportResourceSpecification,
    pub merge_strategy: String,
    pub import_status: String,
    /// The id of the resource the import created, and the name it carries — `None` for a
    /// job that imported nothing. Both are read off the records the import wrote, so a
    /// caller can reach the resource the job reports.
    pub imported_resource_id: Option<String>,
    pub imported_resource_name: Option<String>,
    pub failure_reasons: Vec<String>,
    pub creation_date_time: SystemTime,
    pub last_updated_date_time: SystemTime,
    /// The instant this import falls out of the window the service keeps one for
    /// ([`IMPORT_RETENTION`]).
    pub kept_until: Instant,
    /// The transition the clock owes this import. `None` once it has reached a status
    /// nothing further is owed from. Set it through [`Import::schedule_status`] rather than
    /// by hand.
    pub pending_status: Option<PendingJobStatus>,
}

impl Import {
    /// The import a start records: in progress from the call that submitted it, with the
    /// terminal status the clock owes due [`IMPORT_SETTLES_AFTER`] later.
    ///
    /// The archive the job exists to read is already read when the job is recorded, so the
    /// status the clock owes is the outcome of that read: `failure_reasons` empty for an
    /// import that was applied, and the reasons it was not for one that left the store
    /// untouched.
    #[must_use]
    pub fn started(
        import_id: String,
        resource_specification: ImportResourceSpecification,
        merge_strategy: String,
        imported: Option<(String, String)>,
        failure_reasons: Vec<String>,
        now: SystemTime,
    ) -> Self {
        let (imported_resource_id, imported_resource_name) = match imported {
            Some((id, name)) => (Some(id), Some(name)),
            None => (None, None),
        };
        let mut import = Self {
            import_id,
            resource_specification,
            merge_strategy,
            import_status: IMPORT_STATUS_IN_PROGRESS.to_string(),
            imported_resource_id,
            imported_resource_name,
            failure_reasons: Vec::new(),
            creation_date_time: now,
            last_updated_date_time: now,
            kept_until: Instant::now() + IMPORT_RETENTION,
            pending_status: None,
        };
        let terminal = if failure_reasons.is_empty() {
            IMPORT_STATUS_COMPLETED
        } else {
            IMPORT_STATUS_FAILED
        };
        import.schedule_status(terminal, failure_reasons, IMPORT_SETTLES_AFTER, now);
        import
    }

    /// Apply the status transition the clock has already made due, if any — the same
    /// contract as [`Export::settle`]. The instant the import was last updated moves to the
    /// instant that transition fell due, because that transition is what updated it, and
    /// the reasons the new status reports arrive with it.
    pub fn settle(&mut self) {
        let Some(pending) = self.pending_status.take() else {
            return;
        };
        if Instant::now() >= pending.due {
            self.import_status = pending.status;
            self.failure_reasons = pending.failure_reasons;
            self.last_updated_date_time = pending.due_at;
        } else {
            self.pending_status = Some(pending);
        }
    }

    /// Schedule `status`, and the `failure_reasons` it reports, to become this import's once
    /// `after` has elapsed from `now`, which is the wall clock reading of the call that
    /// scheduled it.
    pub fn schedule_status(
        &mut self,
        status: &str,
        failure_reasons: Vec<String>,
        after: Duration,
        now: SystemTime,
    ) {
        self.pending_status = Some(PendingJobStatus {
            status: status.to_string(),
            due: Instant::now() + after,
            due_at: now + after,
            failure_reasons,
        });
    }

    /// The kind of resource this import is of, as the `ImportResourceType` filter of
    /// `ListImports` names it — read from the one specification the job carries, so the
    /// filter and the stored job cannot disagree about it.
    #[must_use]
    pub fn resource_type(&self) -> &'static str {
        let specification = &self.resource_specification;
        if specification.bot_import_specification.is_some() {
            IMPORT_RESOURCE_TYPE_BOT
        } else if specification.bot_locale_import_specification.is_some() {
            IMPORT_RESOURCE_TYPE_BOT_LOCALE
        } else if specification
            .custom_vocabulary_import_specification
            .is_some()
        {
            IMPORT_RESOURCE_TYPE_CUSTOM_VOCABULARY
        } else {
            IMPORT_RESOURCE_TYPE_TEST_SET
        }
    }

    /// The stored `failureReasons`, as the wire shape renders them: absent rather than an
    /// empty list while the job has reached no status that reports one.
    #[must_use]
    pub fn wire_failure_reasons(&self) -> Option<Vec<String>> {
        (!self.failure_reasons.is_empty()).then(|| self.failure_reasons.clone())
    }

    /// Is this import one a `DeleteImport` removed? Such a job is no longer one of the
    /// account's imports: no listing returns it and no read serves it.
    #[must_use]
    pub fn deleted(&self) -> bool {
        self.import_status == IMPORT_STATUS_DELETING
    }

    /// The bot this import is of, or `None` for an import of a resource that belongs to no
    /// bot.
    ///
    /// An import of a WHOLE bot names no bot in its specification — it CREATES one — so the
    /// bot such a job is an import of is the bot it created, which is the resource it
    /// reports; a job that created none is an import of no bot.
    #[must_use]
    pub fn bot_id(&self) -> Option<&str> {
        let specification = &self.resource_specification;
        if specification.bot_import_specification.is_some() {
            return self.imported_resource_id.as_deref();
        }
        specification
            .bot_locale_import_specification
            .as_ref()
            .map(|locale| locale.bot_id.as_str())
            .or_else(|| {
                specification
                    .custom_vocabulary_import_specification
                    .as_ref()
                    .map(|vocabulary| vocabulary.bot_id.as_str())
            })
    }

    /// The bot version this import is of, under the same contract as [`Import::bot_id`].
    ///
    /// Every import specification of this surface names the draft version, which is what
    /// `ListImports` documents its own `botVersion` as being: "It will always be DRAFT".
    #[must_use]
    pub fn bot_version(&self) -> Option<&str> {
        let specification = &self.resource_specification;
        if specification.bot_import_specification.is_some() {
            return self
                .imported_resource_id
                .as_ref()
                .map(|_| DRAFT_BOT_VERSION);
        }
        specification
            .bot_locale_import_specification
            .as_ref()
            .map(|locale| locale.bot_version.as_str())
            .or_else(|| {
                specification
                    .custom_vocabulary_import_specification
                    .as_ref()
                    .map(|vocabulary| vocabulary.bot_version.as_str())
            })
    }

    /// The locale this import is of, or `None` for an import of a whole bot or of a
    /// resource that belongs to no locale.
    #[must_use]
    pub fn locale_id(&self) -> Option<&str> {
        let specification = &self.resource_specification;
        specification
            .bot_locale_import_specification
            .as_ref()
            .map(|locale| locale.locale_id.as_str())
            .or_else(|| {
                specification
                    .custom_vocabulary_import_specification
                    .as_ref()
                    .map(|vocabulary| vocabulary.locale_id.as_str())
            })
    }

    /// This import as a `ListImports` summary entry.
    #[must_use]
    pub fn summary(&self) -> ImportSummary {
        ImportSummary {
            import_id: Some(self.import_id.clone()),
            imported_resource_id: self.imported_resource_id.clone(),
            imported_resource_name: self.imported_resource_name.clone(),
            import_status: Some(self.import_status.clone()),
            merge_strategy: Some(self.merge_strategy.clone()),
            creation_date_time: Some(to_date_time(self.creation_date_time)),
            last_updated_date_time: Some(to_date_time(self.last_updated_date_time)),
            imported_resource_type: Some(self.resource_type().to_string()),
        }
    }

    /// Is this import past the [`IMPORT_RETENTION`] the service keeps one for?
    #[must_use]
    pub fn expired(&self, now: Instant) -> bool {
        now >= self.kept_until
    }
}

/// How the `ImportResourceType` filter of `ListImports` names an import of a whole bot —
/// the same four kinds the modelled `ImportResourceSpecification` carries a specification
/// for.
pub const IMPORT_RESOURCE_TYPE_BOT: &str = "Bot";
/// See [`IMPORT_RESOURCE_TYPE_BOT`]: an import of one locale of a bot's draft version.
pub const IMPORT_RESOURCE_TYPE_BOT_LOCALE: &str = "BotLocale";
/// See [`IMPORT_RESOURCE_TYPE_BOT`]: an import of the custom vocabulary of one locale.
pub const IMPORT_RESOURCE_TYPE_CUSTOM_VOCABULARY: &str = "CustomVocabulary";
/// See [`IMPORT_RESOURCE_TYPE_BOT`]: an import of a test set.
pub const IMPORT_RESOURCE_TYPE_TEST_SET: &str = "TestSet";

impl ComAmazonawsLexmodelsv2Lexmodelbuildingservicev2State {
    /// Mint an unused `importId`, from the same counter and in the same `[0-9A-Z]{10}`
    /// space [`Self::mint_bot_id`] draws from, and checked against both the issued uploads
    /// and the recorded imports before it is handed out: an id is handed out once, so the
    /// id an import is recorded under is the id its upload was issued under.
    pub fn mint_import_id(&mut self) -> String {
        loop {
            self.id_seq += 1;
            let candidate = render_id(self.id_seq);
            if !self.import_uploads.contains_key(&candidate)
                && !self.imports.contains_key(&candidate)
            {
                return candidate;
            }
        }
    }

    /// Record `import_id` as an id this service issued a write URL for, and answer the
    /// record it stored.
    ///
    /// The issued uploads the service no longer holds go first, so what this map holds is
    /// what a caller asked for inside one window.
    pub fn issue_import_upload(&mut self, import_id: String, now: SystemTime) -> ImportUpload {
        self.drop_expired_import_uploads();
        let upload = ImportUpload::issued(import_id.clone(), now);
        self.import_uploads
            .entry(import_id)
            .or_insert(upload)
            .clone()
    }

    /// The issued upload `import_id` names, or `None` when this store holds no such issued
    /// id — an id this service never issued, one whose window has closed, and one a
    /// `StartImport` has already consumed are all that.
    ///
    /// The issued uploads the service no longer holds go first, so an id past its window is
    /// reported exactly as one nothing was ever issued for: the drop was owed at the instant
    /// that window closed, whether or not anybody called.
    pub fn issued_import_upload(&mut self, import_id: &str) -> Option<&ImportUpload> {
        self.drop_expired_import_uploads();
        self.import_uploads.get(import_id)
    }

    /// Take the issued upload `import_id` names out of the store, or `None` when this store
    /// holds no such issued id — an id this service never issued, one whose window has
    /// closed, and one a `StartImport` has already consumed are all that.
    ///
    /// Starting the import CONSUMES the issued id: the archive is read by the call that
    /// records the job, so nothing is left for a second import to read.
    pub fn take_import_upload(&mut self, import_id: &str) -> Option<ImportUpload> {
        self.drop_expired_import_uploads();
        self.import_uploads.remove(import_id)
    }

    /// The stored import the id names, with any due status transition applied first — the
    /// same contract as [`Self::settled_export`].
    pub fn settled_import(&mut self, import_id: &str) -> Option<&Import> {
        self.drop_expired_imports();
        let import = self.imports.get_mut(import_id)?;
        import.settle();
        Some(import)
    }

    /// Apply every due import transition, so a listing reports the same status a per-import
    /// read would, and drop the imports the service no longer keeps.
    pub fn settle_imports(&mut self) {
        self.drop_expired_imports();
        for import in self.imports.values_mut() {
            import.settle();
        }
    }

    /// Mark the one import the id names as DELETED and answer the record as it then stands —
    /// `None` when the store holds no such import, which is what a delete reports as a
    /// resource that is not there.
    ///
    /// The record is kept, in the status the modelled deletion reports
    /// ([`IMPORT_STATUS_DELETING`]), rather than dropped: "when the deletion is complete, the
    /// import will no longer be returned by the `ListImports` operation and calls to the
    /// `DescribeImport` operation with the import identifier will fail", and the service
    /// distinguishes a job it DELETED from an id it never recorded one under — the deleted
    /// one is read as the resource this control plane no longer holds
    /// ([`super::RESOURCE_NOT_FOUND_MESSAGE`]), the never-recorded one as the import this
    /// read cannot find ([`IMPORT_NOT_FOUND_MESSAGE`]). The record goes for good once it is
    /// past the window the service keeps an import for, which is what keeps the map bounded.
    pub fn delete_import(&mut self, import_id: &str, now: SystemTime) -> Option<Import> {
        self.drop_expired_imports();
        let import = self.imports.get_mut(import_id)?;
        // A job this operation has already removed is no longer one of the account's
        // imports, so a second delete of it names a resource that is not there.
        if import.deleted() {
            return None;
        }
        import.import_status = IMPORT_STATUS_DELETING.to_string();
        import.last_updated_date_time = now;
        import.pending_status = None;
        Some(import.clone())
    }

    /// Drop every import past the window the service keeps one for ([`IMPORT_RETENTION`]) —
    /// the one write a read of this slice makes, because it was owed by the clock rather
    /// than by the call that noticed it. It is also what bounds this map.
    pub fn drop_expired_imports(&mut self) {
        let now = Instant::now();
        self.imports.retain(|_, import| !import.expired(now));
    }

    /// Drop every issued upload past the window it is held for
    /// ([`IMPORT_UPLOAD_RETENTION`]), under the same contract as
    /// [`Self::drop_expired_imports`].
    pub fn drop_expired_import_uploads(&mut self) {
        let now = Instant::now();
        self.import_uploads
            .retain(|_, upload| !upload.expired(now));
    }
}
