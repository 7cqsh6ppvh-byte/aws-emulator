// SPDX-License-Identifier: CC0-1.0

//! The FILE SCANNING one instance holds its chat files to: which of its integration
//! associations scans an attached file, and what the Connect Participant Service is handed so
//! the files of that instance's chats really reach the scanner.
//!
//! One concern, so one file. File scanning has the same TWO halves a chat has: it is
//! CONFIGURED here — an integration association of the [`FILE_SCANNER_INTEGRATION_TYPE`],
//! inside the instance that holds it, so it is dropped with the instance — and it ACTS where
//! an upload is CONFIRMED, which is an operation of the Connect Participant Service
//! (`CompleteAttachmentUpload`), whose own API carries no call that configures it. So the
//! scanner an instance is configured with is PUBLISHED onto the chat sessions that service
//! serves ([`super::publish_chat_file_configuration`], which carries the rest of what an
//! instance allows its chats to attach), and the two services read one configuration instead
//! of each holding a half-true copy of it.

use ::service_com_amazonaws_connectparticipant_amazonconnectparticipantservicelambda as participant;

use super::integration_target::{function_region, integration_function};
use super::{IntegrationAssociationRecord, InstanceRecord};

/// `IntegrationType$FILE_SCANNER`, from the model's own enum
/// (`smithy_query(query="shape",shape="IntegrationType")`): the integration whose target scans
/// the files attached to the instance's contacts.
pub const FILE_SCANNER_INTEGRATION_TYPE: &str = "FILE_SCANNER";

impl InstanceRecord {
    /// The integration association that scans this instance's chat files, if it has one.
    ///
    /// Only an association whose target is a Lambda FUNCTION is one: a scanner is a function
    /// that is invoked for each file ([`integration_function`]), so an association of this
    /// type pointing at a resource of any other kind scans nothing. The associations are
    /// keyed in ascending id order, so an instance carrying more than one resolves to the
    /// same one on every read.
    #[must_use]
    pub fn chat_file_scanner(&self) -> Option<&IntegrationAssociationRecord> {
        self.integration_associations.values().find(|association| {
            association.integration_type == FILE_SCANNER_INTEGRATION_TYPE
                && integration_function(&association.integration_arn).is_some()
        })
    }
}

/// The scanner the Connect Participant Service is handed for the chats of `instance` — and
/// `None` for an instance that has no file scanning configured, whose chats are held to no
/// scan.
///
/// The Region the scanner is invoked in is the Region its own ARN names, and the instance's
/// own Region when the ARN names none ([`function_region`]), as every invoked integration
/// target's is.
#[must_use]
pub fn chat_file_scanner_for(instance: &InstanceRecord) -> Option<participant::state::FileScanner> {
    let association = instance.chat_file_scanner()?;
    Some(participant::state::FileScanner {
        scanner_arn: association.integration_arn.clone(),
        region: function_region(&association.integration_arn, &instance.region),
    })
}
