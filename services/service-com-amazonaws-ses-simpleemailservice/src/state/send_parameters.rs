// SPDX-License-Identifier: CC0-1.0

//! What the REQUEST alone settles about a send of this surface, and how a defect in it
//! reads.
//!
//! Amazon SES reads a send in two stages: the REQUEST's own parameters first — the
//! addresses it names, how many recipients it addresses, the tags it stamps the message
//! with and the identity ARNs it authorizes the send through — and only then the message
//! against the account's own state (its sending switches, its configuration sets, the
//! verification of its sending identities). A parameter the service cannot act on is
//! therefore the caller's mistake whatever the account holds, and it is answered as the
//! parameter fault it is — the `InvalidParameterValue` sender error of this query surface
//! ([`crate::scaffolded::Scaffolded::invalid_parameter_value`]), naming the value that was
//! rejected — rather than as one of the modelled send refusals, which state what the
//! ACCOUNT's own state did to a well-formed request.
//!
//! Each reading lives here once, so the send paths of this surface — [`crate::ops::send_email`],
//! [`crate::ops::send_raw_email`], [`crate::ops::send_templated_email`] and
//! [`crate::ops::send_bulk_templated_email`] — cannot disagree about which request is well
//! formed or about how its defect reads.

use super::{addr_spec, identity_named_by_arn, names_a_resource_here, MAX_RECIPIENTS};
use crate::ops::types::MessageTag;

/// The defect in the tags a send stamps its message with, or `None` when SES would publish
/// them all.
///
/// "A list of tags, in the form of name/value pairs, to apply to an email that you send":
/// the form a tag's name and value have to meet is documented identically by both email
/// APIs of this account, so it is read through the SES family's one statement of it
/// (`service_common::ses_message_tags`) — character set first, then the 256-character
/// ceiling — and reported in that statement's words.
#[must_use]
pub fn tags_defect(tags: &[MessageTag]) -> Option<String> {
    ::service_common::ses_message_tags::tags_defect(
        tags.iter()
            .map(|tag| (tag.name.as_str(), tag.value.as_str())),
    )
}

/// What is wrong with one caller-supplied address of a send, in the words SES reports it
/// with, or `None` for a value that names a mailbox.
///
/// WHICH values are addresses is not decided here: the form is the tree's one reading of a
/// caller-supplied address (`service_common::email_address`), the same reading
/// [`super::is_email_address`] answers from. What belongs to a send is the REPORT — Amazon
/// SES reads an address with the RFC 5322 reader of its mail stack, which states the defect
/// it found rather than the value it found it in, so each sentence below is that report and
/// none of them carries anything from the request.
///
/// A value may arrive behind a display name (`Sender Name <sender@example.com>`), which
/// names the same mailbox, so the addr-spec is what is read ([`addr_spec`]).
#[must_use]
pub fn address_defect(value: &str) -> Option<&'static str> {
    use ::service_common::email_address::AddressDefect;

    let defect = ::service_common::email_address::address_defect(addr_spec(value))?;
    Some(match defect {
        AddressDefect::MissingDomainSeparator => MISSING_FINAL_DOMAIN,
        AddressDefect::MissingLocalPart => MISSING_LOCAL_NAME,
        AddressDefect::MissingDomain => MISSING_DOMAIN,
        AddressDefect::LocalControlOrWhitespace => LOCAL_CONTROL_OR_WHITESPACE,
        AddressDefect::LocalIllegalCharacter => LOCAL_ILLEGAL_CHARACTER,
        AddressDefect::LocalStartsWithDot => LOCAL_STARTS_WITH_DOT,
        AddressDefect::LocalEndsWithDot => LOCAL_ENDS_WITH_DOT,
        AddressDefect::LocalDotDot => LOCAL_DOT_DOT,
        AddressDefect::DomainControlOrWhitespace => DOMAIN_CONTROL_OR_WHITESPACE,
        AddressDefect::DomainIllegalCharacter => DOMAIN_ILLEGAL_CHARACTER,
        AddressDefect::DomainDotDot => DOMAIN_DOT_DOT,
        AddressDefect::DomainIsNotAName => DOMAIN_IS_NOT_A_NAME,
    })
}

/// The first defect among `values`, in the order the request states them, or `None` when
/// every one of them names a mailbox. A member the request does not carry states no address
/// and is not read.
#[must_use]
pub fn addresses_defect<'values>(
    values: impl IntoIterator<Item = &'values str>,
) -> Option<&'static str> {
    values.into_iter().find_map(address_defect)
}

/// A value carrying no `@` at all: there is no domain for the mailbox it names.
const MISSING_FINAL_DOMAIN: &str = "Missing final '@domain'";

/// A value whose `@` is the first character: it names no mailbox in the domain.
const MISSING_LOCAL_NAME: &str = "Missing local name";

/// A value whose `@` is the last character: it names no domain for the mailbox.
const MISSING_DOMAIN: &str = "Missing domain";

/// A mailbox name carrying a character that is not one of an address.
const LOCAL_CONTROL_OR_WHITESPACE: &str = "Local address contains control or whitespace";

/// A mailbox name carrying one of RFC 5322's specials.
const LOCAL_ILLEGAL_CHARACTER: &str = "Local address contains illegal character";

/// A mailbox name whose first character is the atom separator, so its first atom is empty.
const LOCAL_STARTS_WITH_DOT: &str = "Local address starts with dot";

/// A mailbox name whose last character is the atom separator, so its last atom is empty.
const LOCAL_ENDS_WITH_DOT: &str = "Local address ends with dot";

/// A mailbox name with an empty atom inside it.
const LOCAL_DOT_DOT: &str = "Local address contains dot-dot";

/// A domain carrying a character that is not one of a domain name.
const DOMAIN_CONTROL_OR_WHITESPACE: &str = "Domain contains control or whitespace";

/// A domain carrying a character no domain label may.
const DOMAIN_ILLEGAL_CHARACTER: &str = "Domain contains illegal character";

/// A domain with an empty label inside it.
const DOMAIN_DOT_DOT: &str = "Domain contains dot-dot";

/// A domain that is no domain NAME: the form an address member documents is
/// `UserName@[SubDomain.]Domain.TopLevelDomain`, so a value whose domain carries no
/// top-level label names no domain at all. The same sentence reports a value the mail
/// stack's address reader could not read as an address list at all
/// ([`ILLEGAL_ADDRESS`]).
const DOMAIN_IS_NOT_A_NAME: &str = ILLEGAL_ADDRESS;

/// The mail stack's own report of a value it cannot read as an address at all, for a
/// caller value that is no address list rather than one address missing the form in a
/// stated way ([`address_defect`]).
pub const ILLEGAL_ADDRESS: &str = "Illegal address";

/// The sentence a send is refused with when it names no sender at all: neither the `Source`
/// parameter nor, for a message the caller composed itself, a `From` line in the document.
///
/// "If you do not provide a value for this parameter, you must specify a 'From' address in
/// the raw text of the message" (`SendRawEmailRequest$Source`): the originator field is a
/// header the message has to carry, so its absence is reported as the missing header it is,
/// in fixed text that names no value.
pub const MISSING_FROM_HEADER: &str = "Missing required header 'From'.";

/// The sentence a send is refused with when it addresses nobody: "The message must include
/// at least one recipient email address", stated — like the sender above — as the missing
/// recipient header it is.
pub const MISSING_RECIPIENT_HEADER: &str = "Missing required header 'To'.";

/// How a send is refused when it addresses more recipients than one message may carry.
///
/// "The message may not include more than 50 recipients, across the To:, CC: and BCC:
/// fields" ([`MAX_RECIPIENTS`]): fixed text stating the ceiling, with nothing of the request
/// echoed — the count the caller submitted is not what the rule is about.
#[must_use]
pub fn too_many_recipients() -> String {
    format!("Recipient count exceeds {MAX_RECIPIENTS}.")
}

/// The defect in the recipient set of ONE message, or `None` for a set SES would send to.
///
/// How MANY recipients a message may address is read first — it is a property of the set
/// rather than of any one address — and then each address in the order the request states
/// them, so the first malformed recipient is the one reported.
#[must_use]
pub fn recipient_set_defect(recipients: &[String]) -> Option<String> {
    if recipients.len() > MAX_RECIPIENTS {
        return Some(too_many_recipients());
    }
    addresses_defect(recipients.iter().map(String::as_str)).map(str::to_string)
}

/// Which sending-authorization ARN a refusal is about, as Amazon SES names it.
///
/// A send authorizes up to three of its addresses through an ARN of their own — the `From`
/// field of the message, the `Source` the envelope is sent from, and the `Return-Path`
/// bounces are forwarded to — and SES names the one at fault when it reports a value that
/// is no identity of the account, so a caller stating several can tell which it has to
/// correct. A non-raw send states no `From` ARN of its own: its `Source` IS the `From`
/// address of the message SES composes, so its `SourceArn` is that message's From ARN.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthorizationArn {
    /// The ARN authorizing the `From` field of the message.
    From,
    /// The ARN authorizing the `Source` the envelope is sent from.
    Source,
    /// The ARN authorizing the `Return-Path` feedback is forwarded to.
    ReturnPath,
}

impl AuthorizationArn {
    /// The member as the refusal names it.
    fn written(self) -> &'static str {
        match self {
            Self::From => "From",
            Self::Source => "Source",
            Self::ReturnPath => "Return Path",
        }
    }
}

/// The defect in an identity ARN a send authorizes ONE of its addresses with, or `None`
/// when the value names an identity of this account that covers that address.
///
/// `SourceArn`, `FromArn` and `ReturnPathArn` "used only for sending authorization" are
/// each "the ARN of the identity that is associated with the sending authorization policy
/// that permits you to use the email address specified in the … parameter", so each has two
/// things to satisfy. It has to NAME AN IDENTITY: a value that is not an identity ARN of
/// this account in this Region names none, read through the one reading of an identity ARN
/// this service has ([`identity_named_by_arn`], [`names_a_resource_here`]) — what differs
/// from [`super::resolve_identity`] is that the member is an ARN member, so a value that is
/// no ARN at all is not an identity's own name either, and the refusal names the member
/// ([`invalid_identity_arn`]). And the identity it names has to COVER the address it
/// authorizes ([`super::identity_covers_address`]): the address itself, or a domain the
/// address sits in — an ARN naming some other identity authorizes nothing about this
/// address, and SES reports the pair rather than either value alone
/// ([`misaligned_identity_arn`]). An ARN that authorizes an address the request does not
/// state has no address to be weighed against.
#[must_use]
pub fn identity_arn_defect(
    member: AuthorizationArn,
    arn: &str,
    authorized: Option<&str>,
    region: &str,
) -> Option<String> {
    let trimmed = arn.trim();
    let named = identity_named_by_arn(trimmed)
        .filter(|_| names_a_resource_here(trimmed, super::SES_ARN_VENDOR, region));
    let Some(identity) = named else {
        return Some(invalid_identity_arn(member, trimmed));
    };
    let address = addr_spec(authorized?);
    (!super::identity_covers_address(identity, address))
        .then(|| misaligned_identity_arn(address, trimmed))
}

/// How a send is refused when an ARN it authorizes itself with names no identity of this
/// account: the fixed text `The `, ` ARN <`, `> is not a valid SES identity.` around the
/// member at fault ([`AuthorizationArn`]) and the ARN the request supplied, which is the
/// value the caller has to correct.
#[must_use]
pub fn invalid_identity_arn(member: AuthorizationArn, value: &str) -> String {
    format!(
        "The {} ARN <{value}> is not a valid SES identity.",
        member.written()
    )
}

/// How a send is refused when the identity an ARN names does not cover the address that ARN
/// authorizes: the fixed text `The address '`, `' does not align with the given ARN '`, `'.`
/// around the two values the request paired — the mailbox it states for that member and the
/// ARN as it supplied it — because what is wrong is the PAIR and neither value on its own.
#[must_use]
pub fn misaligned_identity_arn(address: &str, arn: &str) -> String {
    format!("The address '{address}' does not align with the given ARN '{arn}'.")
}

/// The identity a send's verification gate WEIGHS for one address, and reports: the identity
/// ARN when the request authorizes that address through one, and the address itself
/// otherwise.
///
/// "This parameter is used only for sending authorization. It is the ARN of the identity
/// that is associated with the sending authorization policy that permits you to use the
/// email address specified in the … parameter": where a send is made under such an
/// authorization, the identity whose verification state governs it is the one the ARN names
/// — and SES reports the identity that failed the check as the REQUEST named it, so the
/// value handed on is the ARN exactly as it arrived. The verification lookup reads an
/// identity ARN down to the identity it names on its own
/// ([`super::ComAmazonawsSesSimpleemailserviceState::is_verified_sender`]).
#[must_use]
pub fn weighed_identity<'send>(arn: Option<&'send str>, address: &'send str) -> &'send str {
    match arn.map(str::trim).filter(|arn| !arn.is_empty()) {
        Some(arn) => arn,
        None => address,
    }
}
