// SPDX-License-Identifier: CC0-1.0

//! A registry's record visibility configuration: the configuration in force, the change that
//! has not taken effect yet, and the precondition a change may be made under.
//!
//! The configuration is "a stringified JSON object" that "controls which records each caller
//! can discover". A registry holds at most one, and it is addressed by a REVISION: a read
//! reports `recordVisibilityConfigurationState.current.revision`, and a later change may
//! name that value as a precondition — "pass it as `revision` in a `put` or `delete` to
//! apply the change only if the configuration hasn't changed since you read it", with
//! `NO_CONFIG` standing for "the registry has none". So the revision has to move with every
//! change this service applies, which is what this module keeps: the document in force, how
//! many changes have reached it, and the one change an in-flight update is carrying.
//!
//! An update of a registry is asynchronous, so a change this service has accepted is not in
//! force yet: it is the `pending` change a read reports beside the configuration in force,
//! and it takes effect when the update it travels with settles.

use crate::ops::types::{
    CurrentRecordVisibilityConfiguration, PendingRecordVisibilityConfiguration,
    RecordVisibilityConfigurationState, RecordVisibilityConfigurationUpdate,
};

/// The revision a precondition names when it expects the registry to hold NO configuration:
/// "`NO_CONFIG` to put the configuration only if the registry has none". It is the one
/// non-numeric value `RecordVisibilityConfigurationRevision`'s own pattern
/// (`^([0-9]+|NO_CONFIG)$`) admits.
pub const NO_CONFIG: &str = "NO_CONFIG";

/// `RecordVisibilityConfigurationChange` of a change that "adds a record visibility
/// configuration or replaces the whole existing configuration".
pub const CHANGE_PUT: &str = "PUT";
/// `RecordVisibilityConfigurationChange` of a change that "removes the record visibility
/// configuration". The whole catalogue is
/// `crate::ops::types::RECORD_VISIBILITY_CONFIGURATION_CHANGE_VALUES`.
pub const CHANGE_DELETE: &str = "DELETE";

/// The member a record visibility configuration document is carried in, as the model names
/// it on the operations that take one — the one word the refusals below name, since what
/// they are about is that member's value.
const CONFIGURATION_MEMBER: &str = "recordVisibilityConfiguration";

/// The record visibility configuration a registry holds, as the writes of it left it.
#[derive(Debug, Default)]
pub struct RecordVisibility {
    /// The document in force, or `None` where the registry has no configuration ("absent
    /// when the registry has no configuration").
    document: Option<String>,
    /// How many changes have been applied to this registry's configuration. The revision of
    /// the configuration in force is this count, so a change that is applied never leaves
    /// the configuration at a revision an earlier one already stood at.
    applied: u64,
    /// The change this registry's in-flight update is carrying: "the change that hasn't
    /// taken effect yet". A registry only accepts an update while it is settled, so a
    /// pending change is always one an update now in flight will apply.
    pending: Option<PendingRecordVisibilityConfiguration>,
}

impl RecordVisibility {
    /// The revision a precondition has to name to match the configuration in force: the
    /// revision of the document in force, or [`NO_CONFIG`] where the registry holds none.
    pub fn revision(&self) -> String {
        match self.document {
            Some(_) => self.applied.to_string(),
            None => NO_CONFIG.to_string(),
        }
    }

    /// Put `document` in force outright, which is what a CREATE of a registry does: a create
    /// names no precondition and leaves nothing pending, so the configuration it supplied is
    /// the registry's first revision.
    pub fn put(&mut self, document: String) {
        self.applied += 1;
        self.document = Some(document);
    }

    /// Why this service refuses `change`, or `None` when it is one it accepts.
    ///
    /// The ONE place a change is admitted, so the document and the precondition are judged
    /// on the same terms wherever a change is accepted from.
    pub fn refusal(
        &self,
        change: &RecordVisibilityConfigurationUpdate,
    ) -> Option<RecordVisibilityRefusal> {
        match change {
            RecordVisibilityConfigurationUpdate::Put(put) => document_refusal(&put.document)
                .map(RecordVisibilityRefusal::Invalid)
                .or_else(|| self.precondition_refusal(put.revision.as_deref())),
            RecordVisibilityConfigurationUpdate::Delete(delete) => {
                // "`NO_CONFIG` on a delete fails with a `ValidationException`": there is no
                // configuration for a delete to remove under that precondition, so the
                // request is not one this service performs rather than one whose
                // precondition failed.
                if delete.revision.as_deref() == Some(NO_CONFIG) {
                    return Some(RecordVisibilityRefusal::Invalid(no_config_delete_message()));
                }
                self.precondition_refusal(delete.revision.as_deref())
            }
        }
    }

    /// Why the precondition `named` does not hold, or `None` when it does — which includes a
    /// change that named none: "omit the revision to apply the change unconditionally".
    fn precondition_refusal(&self, named: Option<&str>) -> Option<RecordVisibilityRefusal> {
        let named = named?;
        let in_force = self.revision();
        (named != in_force).then(|| {
            RecordVisibilityRefusal::Precondition(revision_mismatch_message(named, &in_force))
        })
    }

    /// Hold `change` as the change this registry's update applies when it settles. It is not
    /// in force until then, so what a read reports for it is the `pending` change.
    pub fn arm(&mut self, change: &RecordVisibilityConfigurationUpdate) {
        self.pending = Some(match change {
            RecordVisibilityConfigurationUpdate::Put(put) => {
                PendingRecordVisibilityConfiguration {
                    change: CHANGE_PUT.to_string(),
                    // "Present only for a `PUT` change."
                    document: Some(put.document.clone()),
                }
            }
            RecordVisibilityConfigurationUpdate::Delete(_) => {
                PendingRecordVisibilityConfiguration {
                    change: CHANGE_DELETE.to_string(),
                    document: None,
                }
            }
        });
    }

    /// Apply the change this registry was carrying, if any: the step the clock owes a
    /// registry whose update settles.
    pub fn apply_pending(&mut self) {
        let Some(pending) = self.pending.take() else {
            return;
        };
        self.applied += 1;
        self.document = if pending.change == CHANGE_PUT {
            pending.document
        } else {
            None
        };
    }

    /// What a read of the registry reports for its record visibility configuration: the
    /// configuration in force and the change that has not taken effect yet.
    ///
    /// A registry with neither reports an absent member rather than a structure with nothing
    /// in it, so the member is populated only where this registry has a configuration or a
    /// change to one.
    pub fn reported(&self) -> Option<RecordVisibilityConfigurationState> {
        let current = self
            .document
            .as_ref()
            .map(|document| CurrentRecordVisibilityConfiguration {
                document: document.clone(),
                revision: self.applied.to_string(),
            });
        (current.is_some() || self.pending.is_some()).then(|| RecordVisibilityConfigurationState {
            current,
            pending: self.pending.clone(),
        })
    }
}

/// Why this service refuses a change to a registry's record visibility configuration.
///
/// The two are different classes of failure and the operations that accept a change answer
/// each with the error its own model declares for that class: a precondition that does not
/// hold is a conflict with the resource as it stands, and a change this service does not
/// perform at all is a failure of the request itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecordVisibilityRefusal {
    /// The revision the request named is not the one in force: "if the precondition isn't
    /// met, the request fails with a `ConflictException`".
    Precondition(String),
    /// The change is not one this service performs, whatever the stored configuration is.
    Invalid(String),
}

/// How this service refuses a document that is not the content the member carries: the
/// member's name, the fixed text, and — for a document that is not JSON at all — the reading
/// of where the parse stopped, in the tree's shared words
/// ([`::service_common::json_parse_fault`]) so two services handed one document cannot
/// disagree about where it went wrong. Beyond the token the parser quotes, nothing of the
/// `@sensitive` document is written into the refusal.
pub fn document_refusal(document: &str) -> Option<String> {
    match ::serde_json::from_str::<::serde_json::Value>(document) {
        // "A registry's record visibility configuration, as a stringified JSON object": a
        // document that parses as some other JSON value is not one.
        Ok(value) => (!value.is_object()).then(|| format!("{CONFIGURATION_MEMBER} is not a JSON object")),
        Err(error) => Some(format!(
            "{CONFIGURATION_MEMBER} is not valid JSON: {}",
            reading(document, &error)
        )),
    }
}

/// Where `document` stopped parsing, in the words this service's refusals quote.
///
/// `error` is the parse that refused `document`: call this where that parse failed, and
/// nowhere else.
fn reading(document: &str, error: &::serde_json::Error) -> String {
    match ::service_common::json_parse_fault::unrecognized_token(document, error) {
        Some((word, _line, _column)) => format!(
            "Unrecognized token '{word}': was expecting ({})",
            ::service_common::json_parse_fault::VALUE_CLASSES
        ),
        None => ::service_common::json_parse_fault::unexpected_input(document, error),
    }
}

/// How this service refuses a change whose precondition does not hold: the revision the
/// request named and the one in force, which is a number for a registry that holds a
/// configuration and [`NO_CONFIG`] for one that does not. The ONE place this sentence is
/// written, so a put and a delete word the same failure the same way.
fn revision_mismatch_message(named: &str, in_force: &str) -> String {
    format!(
        "The record visibility configuration revision {named} does not match the revision in \
         force, {in_force}."
    )
}

/// How this service refuses a delete made under the precondition that there is nothing to
/// delete. Wholly fixed text: the value it names is the only one the sentence is about.
fn no_config_delete_message() -> String {
    format!("{NO_CONFIG} is not a revision a record visibility configuration delete accepts.")
}
