// SPDX-License-Identifier: CC0-1.0

//! The responsibility transfers this organization is a participant in, and the handshake
//! an invitation to make one travels as.
//!
//! A transfer is "the arrangement between two management accounts where one account
//! designates the other with specified responsibilities for their organization"
//! (`ResponsibilityTransfer`'s own documentation), so it is a record of THIS control
//! plane: the account that manages another organization's responsibilities holds the
//! transfer as an INBOUND one ("transfers that allow you to manage the specified
//! responsibilities for another organization", `ListInboundResponsibilityTransfers`),
//! and the organization that lets an outside account manage its own holds the matching
//! OUTBOUND one.
//!
//! One concern in one file, so a transfer's whole identity — the organization it belongs
//! to, the direction the responsibility travels in and the transfer's own id, which is
//! exactly what `ResponsibilityTransferArn`'s pattern spells — is minted in ONE place,
//! and every service that addresses a transfer of this organization (an ARN is an
//! Organizations resource whichever control plane names it) resolves it against these
//! records rather than against a copy of its own.

use super::*;
use crate::ops::types::{
    Handshake, HandshakeParty, HandshakeResource, ResponsibilityTransfer, TransferParticipant,
};

/// One stored responsibility transfer, keyed in the store by its `rt-…` id.
///
/// The members are NON-optional wherever a stored transfer always has one, the way every
/// other record of this module is: a transfer always has an id, an ARN, a name, a type, a
/// status, a direction, both participants, a start instant and the handshake it was
/// invited by, while `end_timestamp` is absent until a termination sets one.
#[derive(Debug, Clone)]
pub struct ResponsibilityTransferRecord {
    /// The `rt-…` id of the transfer itself.
    pub id: String,
    /// The full `ResponsibilityTransferArn`: the management account, the organization,
    /// the transfer type, the direction and the id.
    pub arn: String,
    /// "Name assigned to the transfer" (`ResponsibilityTransfer.Name`).
    pub name: String,
    /// The `ResponsibilityTransferType` of the responsibilities being designated; the
    /// enum carries one value, `BILLING` ("Currently, only `BILLING` is supported").
    pub transfer_type: String,
    /// The `ResponsibilityTransferStatus` this transfer stands in.
    pub status: String,
    /// The direction segment of the ARN, from the holder's point of view:
    /// [`TRANSFER_DIRECTION_INBOUND`] or [`TRANSFER_DIRECTION_OUTBOUND`].
    pub direction: String,
    /// "Account that allows another account external to its organization to manage the
    /// specified responsibilities for the organization" (`ResponsibilityTransfer.Source`).
    pub source: TransferParticipantRecord,
    /// "Account that manages the specified responsibilities for another organization"
    /// (`ResponsibilityTransfer.Target`).
    pub target: TransferParticipantRecord,
    /// "Timestamp when the transfer starts", as the invitation asked for it.
    pub start_timestamp: ::aws_smithy_types::DateTime,
    /// "Timestamp when the transfer ends", absent while nothing has ended it.
    pub end_timestamp: Option<::aws_smithy_types::DateTime>,
    /// The handshake this transfer is being arranged through.
    pub handshake: HandshakeRecord,
    /// The tags the invitation attached to the transfer.
    pub tags: Vec<Tag>,
}

impl ResponsibilityTransferRecord {
    /// This record as the modelled `ResponsibilityTransfer` an operation returns.
    pub fn to_modelled(&self) -> ResponsibilityTransfer {
        ResponsibilityTransfer {
            arn: Some(self.arn.clone()),
            name: Some(self.name.clone()),
            id: Some(self.id.clone()),
            r#type: Some(self.transfer_type.clone()),
            status: Some(self.status.clone()),
            source: Some(self.source.to_modelled()),
            target: Some(self.target.to_modelled()),
            start_timestamp: Some(self.start_timestamp),
            end_timestamp: self.end_timestamp,
            active_handshake_id: Some(self.handshake.id.clone()),
        }
    }
}

/// One participant of a transfer: the management account of one of the two organizations.
///
/// Both members are `Option` because an invitation may name the other party by EMAIL
/// rather than by account id, in which case its account id is not known to this
/// organization until the invitation is answered — and a value nothing knows is left
/// absent rather than invented.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TransferParticipantRecord {
    /// "ID for the management account" (`TransferParticipant.ManagementAccountId`).
    pub management_account_id: Option<String>,
    /// "Email address for the management account"
    /// (`TransferParticipant.ManagementAccountEmail`).
    pub management_account_email: Option<String>,
}

impl TransferParticipantRecord {
    /// This record as the modelled `TransferParticipant`.
    pub fn to_modelled(&self) -> TransferParticipant {
        TransferParticipant {
            management_account_id: self.management_account_id.clone(),
            management_account_email: self.management_account_email.clone(),
        }
    }
}

/// One stored handshake: "the secure exchange of information between two Amazon Web
/// Services accounts: a sender and a recipient" (`Handshake`'s own documentation).
#[derive(Debug, Clone)]
pub struct HandshakeRecord {
    /// The `h-…` id of the handshake.
    pub id: String,
    /// The full `HandshakeArn`, whose resource segment is the handshake's action in the
    /// lowercase form that pattern spells (`handshake/o-…/<action>/h-…`).
    pub arn: String,
    /// The `HandshakeState` this handshake stands in.
    pub state: String,
    /// The `ActionType` this handshake carries out.
    pub action: String,
    /// "Timestamp when the handshake request was made".
    pub requested_timestamp: ::aws_smithy_types::DateTime,
    /// "Timestamp when the handshake expires".
    pub expiration_timestamp: ::aws_smithy_types::DateTime,
    /// The participants, the inviting organization included — which is the one context
    /// `HandshakePartyType`'s `ORGANIZATION` is used in.
    pub parties: Vec<HandshakePartyRecord>,
    /// The additional details of the handshake, each typed by `HandshakeResourceType`.
    pub resources: Vec<HandshakeResourceRecord>,
}

impl HandshakeRecord {
    /// This record as the modelled `Handshake` an operation returns.
    pub fn to_modelled(&self) -> Handshake {
        Handshake {
            id: Some(self.id.clone()),
            arn: Some(self.arn.clone()),
            parties: Some(
                self.parties
                    .iter()
                    .map(HandshakePartyRecord::to_modelled)
                    .collect(),
            ),
            state: Some(self.state.clone()),
            requested_timestamp: Some(self.requested_timestamp),
            expiration_timestamp: Some(self.expiration_timestamp),
            action: Some(self.action.clone()),
            resources: Some(
                self.resources
                    .iter()
                    .map(HandshakeResourceRecord::to_modelled)
                    .collect(),
            ),
        }
    }

    /// The party this handshake was SENT to: the one that is not the inviting
    /// organization. It is what decides whether a second invitation is a duplicate of
    /// this one.
    pub fn invited_party(&self) -> Option<&HandshakePartyRecord> {
        self.parties
            .iter()
            .find(|party| party.party_type != HANDSHAKE_PARTY_TYPE_ORGANIZATION)
    }
}

/// One participant of a handshake, as `HandshakeParty` reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HandshakePartyRecord {
    /// "ID for the participant: Acccount ID, organization ID, or email address."
    pub id: String,
    /// The `HandshakePartyType` the id is of.
    pub party_type: String,
}

impl HandshakePartyRecord {
    /// This record as the modelled `HandshakeParty`.
    pub fn to_modelled(&self) -> HandshakeParty {
        HandshakeParty {
            id: self.id.clone(),
            r#type: self.party_type.clone(),
        }
    }
}

/// One additional detail of a handshake: a value and the `HandshakeResourceType` that
/// says how to read it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HandshakeResourceRecord {
    pub resource_type: String,
    pub value: String,
}

impl HandshakeResourceRecord {
    /// This record as the modelled `HandshakeResource`. The nested `Resources` list is
    /// absent: these details carry no details of their own.
    pub fn to_modelled(&self) -> HandshakeResource {
        HandshakeResource {
            value: Some(self.value.clone()),
            r#type: Some(self.resource_type.clone()),
            resources: None,
        }
    }
}

/// What one `InviteOrganizationToTransferResponsibility` request asks for, read into the
/// values the store needs — so the handler validates the request and this module decides
/// a transfer's identity.
#[derive(Debug, Clone)]
pub struct ResponsibilityTransferInvitation {
    /// The `ResponsibilityTransferType` of the responsibilities being designated.
    pub transfer_type: String,
    /// `SourceName`: "Name you want to assign to the transfer."
    pub name: String,
    /// The invited party, exactly as the request spelled it: the management account of
    /// the organization whose responsibilities the caller is asking to manage.
    pub party: HandshakePartyRecord,
    /// `Notes`: "Additional information that you want to include in the invitation."
    pub notes: Option<String>,
    /// "Timestamp when the recipient will begin managing the specified
    /// responsibilities."
    pub start_timestamp: ::aws_smithy_types::DateTime,
    /// The tags to attach to the transfer.
    pub tags: Vec<Tag>,
}

impl ComAmazonawsOrganizationsAwsorganizationsv20161128State {
    /// The transfer `id` names, or `None` when this organization has no such transfer —
    /// the existence decision behind `ResponsibilityTransferNotFoundException`.
    pub fn responsibility_transfer(&self, id: &str) -> Option<&ResponsibilityTransferRecord> {
        self.responsibility_transfers.get(id)
    }

    /// The transfers of `direction`, in id order: the stable sequence a listing of one
    /// side of the organization's transfers reports.
    pub fn responsibility_transfers_of(
        &self,
        direction: &str,
    ) -> Vec<&ResponsibilityTransferRecord> {
        self.responsibility_transfers
            .values()
            .filter(|transfer| transfer.direction == direction)
            .collect()
    }

    /// The transfer whose handshake is still awaiting an answer from `party`, if any.
    ///
    /// "A handshake with the same action and target already exists" is what
    /// `DuplicateHandshakeException` is for, so this is the decision behind it: the action
    /// is the same for every invitation of this kind, and the target is the invited party.
    /// A handshake that has been answered or has lapsed holds nothing back.
    pub fn pending_responsibility_transfer_handshake(
        &self,
        party: &HandshakePartyRecord,
    ) -> Option<&ResponsibilityTransferRecord> {
        self.responsibility_transfers.values().find(|transfer| {
            transfer.handshake.state == HANDSHAKE_STATE_REQUESTED
                && transfer.handshake.invited_party() == Some(party)
        })
    }

    /// Mint and store the INBOUND transfer, and the handshake it is being arranged
    /// through, that one invitation creates; the stored transfer's id is handed back.
    ///
    /// The caller is asking to manage another organization's responsibilities, so from
    /// this organization's side the transfer is inbound and this organization's
    /// management account is its TARGET — the participant that "manages the specified
    /// responsibilities for another organization" — while the invited party is its
    /// SOURCE. Nothing here answers for the other organization: the handshake is
    /// `REQUESTED` ("Handshake awaiting a response from the recipient") and the transfer
    /// is `REQUESTED` with it, because only the recipient's own answer moves either.
    ///
    /// `None` when this account is in no organization, which is the request's
    /// `AWSOrganizationsNotInUseException`, and when the store is at
    /// [`MAX_INBOUND_RESPONSIBILITY_TRANSFERS`] — the handler decides each before it
    /// calls, so a `None` here writes nothing.
    pub fn invite_responsibility_transfer(
        &mut self,
        invitation: ResponsibilityTransferInvitation,
    ) -> Option<String> {
        let organization = self.organization.as_ref()?;
        let organization_id = organization.id.clone();
        let management_account_id = organization.master_account_id.clone();
        let management_account_email = organization.master_account_email.clone();
        if self
            .responsibility_transfers_of(TRANSFER_DIRECTION_INBOUND)
            .len()
            >= MAX_INBOUND_RESPONSIBILITY_TRANSFERS
        {
            return None;
        }

        let transfer_id = self.mint_responsibility_transfer_id();
        let handshake_id = self.mint_handshake_id();
        let requested = ::std::time::SystemTime::now();
        // `SystemTime + Duration` panics on overflow, so the instant is computed without
        // one: an unrepresentable expiry falls back to the request instant rather than
        // taking the process down.
        let expires = requested.checked_add(HANDSHAKE_LIFETIME).unwrap_or(requested);
        let transfer_type_segment = invitation.transfer_type.to_ascii_lowercase();
        // The type segment of a `ResponsibilityTransferArn` is the transfer's type in the
        // lowercase the pattern spells it in (`/(billing)/`), so it follows the member
        // rather than being written twice.

        let mut resources = vec![
            HandshakeResourceRecord {
                resource_type: HANDSHAKE_RESOURCE_ORGANIZATION.to_string(),
                value: organization_id.clone(),
            },
            HandshakeResourceRecord {
                resource_type: HANDSHAKE_RESOURCE_MANAGEMENT_ACCOUNT.to_string(),
                value: management_account_id.clone(),
            },
            HandshakeResourceRecord {
                resource_type: HANDSHAKE_RESOURCE_MANAGEMENT_EMAIL.to_string(),
                value: management_account_email.clone(),
            },
            HandshakeResourceRecord {
                resource_type: HANDSHAKE_RESOURCE_TRANSFER_TYPE.to_string(),
                value: invitation.transfer_type.clone(),
            },
            HandshakeResourceRecord {
                resource_type: HANDSHAKE_RESOURCE_RESPONSIBILITY_TRANSFER.to_string(),
                value: transfer_id.clone(),
            },
        ];
        if let Some(notes) = invitation.notes.clone() {
            resources.push(HandshakeResourceRecord {
                resource_type: HANDSHAKE_RESOURCE_NOTES.to_string(),
                value: notes,
            });
        }

        let handshake = HandshakeRecord {
            arn: ::engine::emulator_arn(
                ARN_SERVICE,
                ARN_REGION,
                &format!(
                    "handshake/{organization_id}/{HANDSHAKE_ACTION_SEGMENT_TRANSFER_RESPONSIBILITY}/{handshake_id}"
                ),
            ),
            id: handshake_id,
            state: HANDSHAKE_STATE_REQUESTED.to_string(),
            action: HANDSHAKE_ACTION_TRANSFER_RESPONSIBILITY.to_string(),
            requested_timestamp: ::aws_smithy_types::DateTime::from(requested),
            expiration_timestamp: ::aws_smithy_types::DateTime::from(expires),
            parties: vec![
                HandshakePartyRecord {
                    id: organization_id.clone(),
                    party_type: HANDSHAKE_PARTY_TYPE_ORGANIZATION.to_string(),
                },
                invitation.party.clone(),
            ],
            resources,
        };

        let record = ResponsibilityTransferRecord {
            arn: ::engine::emulator_arn(
                ARN_SERVICE,
                ARN_REGION,
                &format!(
                    "transfer/{organization_id}/{transfer_type_segment}/{TRANSFER_DIRECTION_INBOUND}/{transfer_id}"
                ),
            ),
            id: transfer_id.clone(),
            name: invitation.name,
            transfer_type: invitation.transfer_type,
            status: TRANSFER_STATUS_REQUESTED.to_string(),
            direction: TRANSFER_DIRECTION_INBOUND.to_string(),
            source: participant_of(&invitation.party),
            target: TransferParticipantRecord {
                management_account_id: Some(management_account_id),
                management_account_email: Some(management_account_email),
            },
            start_timestamp: invitation.start_timestamp,
            end_timestamp: None,
            handshake,
            tags: invitation.tags,
        };
        self.responsibility_transfers
            .insert(transfer_id.clone(), record);
        Some(transfer_id)
    }

    /// Mint a transfer id: `rt-` plus [`RESPONSIBILITY_TRANSFER_SUFFIX_LEN`] characters,
    /// the form `ResponsibilityTransferId`'s pattern `^rt-[0-9a-z]{8,32}$` requires.
    pub fn mint_responsibility_transfer_id(&mut self) -> String {
        let suffix = self.mint_suffix(RESPONSIBILITY_TRANSFER_SUFFIX_LEN);
        format!("{RESPONSIBILITY_TRANSFER_ID_PREFIX}{suffix}")
    }

    /// Mint a handshake id: `h-` plus [`HANDSHAKE_SUFFIX_LEN`] characters, the form
    /// `HandshakeId`'s pattern `^h-[0-9a-z]{8,32}$` requires.
    pub fn mint_handshake_id(&mut self) -> String {
        let suffix = self.mint_suffix(HANDSHAKE_SUFFIX_LEN);
        format!("{HANDSHAKE_ID_PREFIX}{suffix}")
    }
}

/// The transfer participant an invited party stands for: an account id when the party was
/// named by account, an email address when it was named by email.
///
/// Nothing else is known about the other organization's management account until it
/// answers, so the member the party did not carry is left absent.
fn participant_of(party: &HandshakePartyRecord) -> TransferParticipantRecord {
    if party.party_type == HANDSHAKE_PARTY_TYPE_EMAIL {
        TransferParticipantRecord {
            management_account_id: None,
            management_account_email: Some(party.id.clone()),
        }
    } else {
        TransferParticipantRecord {
            management_account_id: Some(party.id.clone()),
            management_account_email: None,
        }
    }
}

/// The `ResponsibilityTransferStatus` of a transfer whose handshake is still awaiting the
/// recipient's answer.
pub const TRANSFER_STATUS_REQUESTED: &str = "REQUESTED";

/// The direction segment of the ARN of a transfer that lets the holder manage another
/// organization's responsibilities (`ListInboundResponsibilityTransfers`).
pub const TRANSFER_DIRECTION_INBOUND: &str = "inbound";

/// The direction segment of the ARN of a transfer that lets an account outside the
/// holder's organization manage the holder's own responsibilities
/// (`ListOutboundResponsibilityTransfers`).
pub const TRANSFER_DIRECTION_OUTBOUND: &str = "outbound";

/// The `rt-` prefix of a transfer id.
pub const RESPONSIBILITY_TRANSFER_ID_PREFIX: &str = "rt-";

/// The suffix length of a minted transfer id. `ResponsibilityTransferId`'s pattern
/// requires 8 to 32 characters after `rt-`; this is the low end of that range.
const RESPONSIBILITY_TRANSFER_SUFFIX_LEN: u32 = 8;

/// The `h-` prefix of a handshake id.
pub const HANDSHAKE_ID_PREFIX: &str = "h-";

/// The suffix length of a minted handshake id, within `HandshakeId`'s modelled 8..32.
const HANDSHAKE_SUFFIX_LEN: u32 = 8;

/// The `HandshakeState` of a handshake "awaiting a response from the recipient".
pub const HANDSHAKE_STATE_REQUESTED: &str = "REQUESTED";

/// The `ActionType` of a handshake that arranges a responsibility transfer.
pub const HANDSHAKE_ACTION_TRANSFER_RESPONSIBILITY: &str = "TRANSFER_RESPONSIBILITY";

/// The action segment of such a handshake's ARN: `HandshakeArn`'s pattern spells that
/// segment `[a-z_]{1,32}`, so it is the action in lowercase.
pub const HANDSHAKE_ACTION_SEGMENT_TRANSFER_RESPONSIBILITY: &str = "transfer_responsibility";

/// The `HandshakePartyType` that identifies the INVITING organization, which is the one
/// context it is used in ("ORGANIZATION is valid only in the response context").
pub const HANDSHAKE_PARTY_TYPE_ORGANIZATION: &str = "ORGANIZATION";

/// The `HandshakePartyType` of a party named by its 12-digit account id.
pub const HANDSHAKE_PARTY_TYPE_ACCOUNT: &str = "ACCOUNT";

/// The `HandshakePartyType` of a party named by email address.
pub const HANDSHAKE_PARTY_TYPE_EMAIL: &str = "EMAIL";

/// The `HandshakePartyType` values an invitation's `Target` may carry: "Valid input
/// values are ACCOUNT and EMAIL" (`HandshakeParty.Type`'s own documentation).
pub const HANDSHAKE_TARGET_PARTY_TYPES: [&str; 2] =
    [HANDSHAKE_PARTY_TYPE_ACCOUNT, HANDSHAKE_PARTY_TYPE_EMAIL];

/// The `HandshakeResourceType` carrying the inviting organization's id.
pub const HANDSHAKE_RESOURCE_ORGANIZATION: &str = "ORGANIZATION";

/// The `HandshakeResourceType` carrying the inviting organization's management account.
pub const HANDSHAKE_RESOURCE_MANAGEMENT_ACCOUNT: &str = "MANAGEMENT_ACCOUNT";

/// The `HandshakeResourceType` carrying that management account's email address.
pub const HANDSHAKE_RESOURCE_MANAGEMENT_EMAIL: &str = "MANAGEMENT_EMAIL";

/// The `HandshakeResourceType` carrying the type of responsibilities being designated.
pub const HANDSHAKE_RESOURCE_TRANSFER_TYPE: &str = "TRANSFER_TYPE";

/// The `HandshakeResourceType` carrying the transfer the handshake arranges.
pub const HANDSHAKE_RESOURCE_RESPONSIBILITY_TRANSFER: &str = "RESPONSIBILITY_TRANSFER";

/// The `HandshakeResourceType` carrying the notes the invitation included.
pub const HANDSHAKE_RESOURCE_NOTES: &str = "NOTES";

/// How long a handshake this service mints stays open for an answer.
///
/// A CHOSEN span, of the 15 days AWS Organizations gives an invitation to be answered in:
/// a handshake "awaiting a response from the recipient" has to stop waiting at some
/// point, and the recipient of a transfer invitation is a management account outside this
/// emulator, so the instant is recorded on the handshake rather than waited for.
const HANDSHAKE_LIFETIME: ::std::time::Duration =
    ::std::time::Duration::from_secs(15 * 24 * 60 * 60);

/// How many INBOUND responsibility transfers this emulator stores for the organization.
///
/// A CHOSEN bound, not a published quota: an invitation is a caller-driven create and
/// nothing in this slice removes a transfer, so the growth site carries a cap the way
/// every other one here does. An invitation past the cap is REFUSED with the modelled
/// `ConstraintViolationException` whose reason names exactly this limit
/// ([`RESPONSIBILITY_TRANSFER_MAX_INBOUND_QUOTA_VIOLATION_REASON`]) rather than served by
/// forgetting a transfer the organization still has.
pub const MAX_INBOUND_RESPONSIBILITY_TRANSFERS: usize = 100;

/// The `ResponsibilityTransferNotFoundException` message for an id that names no transfer
/// of this organization: the sentence the error itself states, word for word
/// (`smithy_query(query="doc",shape="ResponsibilityTransferNotFoundException")`).
pub const RESPONSIBILITY_TRANSFER_NOT_FOUND_MESSAGE: &str =
    "We can't find a transfer that you specified.";

/// The `InvalidInputExceptionReason` for a `Target.Type` that is not one an invitation may
/// carry.
pub const INVALID_PARTY_TYPE_TARGET_REASON: &str = "INVALID_PARTY_TYPE_TARGET";

/// The `InvalidInputExceptionReason` for a `Target.Id` that is not of the form its party
/// type requires.
pub const INVALID_PATTERN_TARGET_ID_REASON: &str = "INVALID_PATTERN_TARGET_ID";

/// The `InvalidInputExceptionReason` for an `EMAIL` party whose id is not an address.
pub const INVALID_EMAIL_ADDRESS_TARGET_REASON: &str = "INVALID_EMAIL_ADDRESS_TARGET";

/// The `HandshakeConstraintViolationExceptionReason` for an invitation whose target is the
/// caller's own organization: the two sides of a transfer are two organizations.
pub const SOURCE_AND_TARGET_CANNOT_MATCH_REASON: &str = "SOURCE_AND_TARGET_CANNOT_MATCH";

/// The `ConstraintViolationExceptionReason` for an invitation past
/// [`MAX_INBOUND_RESPONSIBILITY_TRANSFERS`].
pub const RESPONSIBILITY_TRANSFER_MAX_INBOUND_QUOTA_VIOLATION_REASON: &str =
    "RESPONSIBILITY_TRANSFER_MAX_INBOUND_QUOTA_VIOLATION";

/// The `DuplicateHandshakeException` message for a second invitation to a party that still
/// has one open: the sentence the error itself states, word for word
/// (`smithy_query(query="doc",shape="DuplicateHandshakeException")`'s first sentence).
pub const DUPLICATE_HANDSHAKE_MESSAGE: &str =
    "A handshake with the same action and target already exists.";

/// Whether `id` is a 12-digit account id, the form `AccountId`'s pattern `^\d{12}$`
/// requires of an `ACCOUNT` party.
pub fn is_account_id(id: &str) -> bool {
    id.len() == 12 && id.bytes().all(|digit| digit.is_ascii_digit())
}

/// Whether `id` is an email address of the form `Email`'s pattern
/// `^[^\s@]+@[^\s@]+\.[^\s@]+$` requires of an `EMAIL` party: a local part, one `@`, and
/// a domain carrying a dot, with no whitespace anywhere.
pub fn is_email_address(id: &str) -> bool {
    let mut halves = id.split('@');
    let Some(local) = halves.next() else {
        return false;
    };
    let Some(domain) = halves.next() else {
        return false;
    };
    let unbroken = |part: &str| !part.is_empty() && !part.bytes().any(|byte| byte.is_ascii_whitespace());
    halves.next().is_none()
        && unbroken(local)
        && unbroken(domain)
        && domain.split('.').filter(|label| !label.is_empty()).count() > 1
        && !domain.starts_with('.')
        && !domain.ends_with('.')
}
