// SPDX-License-Identifier: CC0-1.0

//! The PARAMETERS of a send of the classic SES surface, end to end over the awsQuery wire.
//!
//! Every assertion goes through `MultiServiceRouter::dispatch`, so each call is a real
//! awsQuery request: form-urlencoded body in, XML out, one shared engine behind all of them.
//!
//! The rule these cases pin: **a send request whose own parameters Amazon SES cannot act on
//! — a message tag outside the form `MessageTag$Name`/`MessageTag$Value` document, an
//! address member that names no mailbox, a recipient set past the published ceiling, a send
//! that states no sender or no recipient at all, or a sending-authorization `*Arn` member
//! that names no identity of this account covering the address it authorizes — is refused
//! HTTP 400 with the `InvalidParameterValue` sender error of this query surface, carrying
//! the sentence for the parameter at fault, and the refusal is reached BEFORE anything the
//! account holds is read: its configuration sets, its sending switches and the verification
//! state of its sending identities.** The errors the operations MODEL
//! (`smithy_query(query="operation",operation="SendEmail")`: `AccountSendingPausedException`,
//! `ConfigurationSetDoesNotExistException`, `ConfigurationSetSendingPausedException`,
//! `MailFromDomainNotVerifiedException`, `MessageRejected`) state what the ACCOUNT's own
//! state did to a well-formed request, and stay what a well-formed request is refused with
//! — including the unverified-identity `MessageRejected`, whose failed-identity list names
//! each identity as the REQUEST named it, an identity ARN included.
//!
//! The rows span what the rule generalises over: which send path carries the request (the
//! message as parts, the message as a MIME document the caller composed, the message from a
//! stored template), which member carries the value (every address field of a send, each
//! `*Arn` member and its X-header, the tag name and the tag value), which way the value
//! misses the form (each class of address defect, the character set, the 256-character
//! ceiling, a repeated tag name), and the published counts, driven at the bound and one past
//! it.

use crate::harness::{
    account, call, element, emulator_and_engine, error_envelope, field, grant_production_access,
    settle_verifications, Field, REGION,
};
use service_com_amazonaws_ses_simpleemailservice::state::MAX_RECIPIENTS;
use smithy_server_runtime::MultiServiceRouter;
use std::sync::Arc;

/// The error code the query surface answers a parameter it cannot act on with.
const INVALID_PARAMETER_VALUE: &str = "InvalidParameterValue";

/// The modelled error a WELL-FORMED send is refused with when the account has not verified
/// the identity it would send from.
const MESSAGE_REJECTED: &str = "MessageRejected";

/// The identity every accepted send here is from, verified in the account these cases run
/// against.
const SENDER: &str = "sender@example.com";

/// A sender the account has NOT verified, so a well-formed send from it is refused for its
/// identity: a parameter fault has to be answered ahead of that gate, which is what the
/// rows carrying one use it to show.
const UNVERIFIED_SENDER: &str = "stranger@example.org";

/// The single recipient a send that is not about its recipients addresses.
const RECIPIENT: &str = "reader@example.net";

/// The template the templated send renders, created through the service's own operation.
const TEMPLATE: &str = "parameter-faults";

/// A raw message from `from` to `to`, with the blank line SES requires between the header
/// block and the body.
fn raw_message(from: &str, to: &str) -> String {
    format!("From: {from}\r\nTo: {to}\r\nSubject: Quarterly report\r\n\r\nSee attached.\r\n")
}

/// `RawMessage.Data` carrying `raw`, which is how a MIME document reaches an awsQuery
/// request: the member is a blob, so the wire carries it base64-encoded.
fn raw_data(raw: &str) -> Field {
    field("RawMessage.Data", ::aws_smithy_types::base64::encode(raw))
}

/// Which send path a row drives: the three operations of this surface that send ONE message
/// for a request, each stating the same members its own way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Path {
    /// `SendEmail`, which carries the message as its parts.
    Simple,
    /// `SendRawEmail`, which carries the message as a MIME document.
    Raw,
    /// `SendTemplatedEmail`, which renders the message from a stored template.
    Templated,
}

/// Every path, for a row that holds on all of them.
const EVERY_PATH: [Path; 3] = [Path::Simple, Path::Raw, Path::Templated];

impl Path {
    /// The operation this path calls.
    fn action(self) -> &'static str {
        match self {
            Self::Simple => "SendEmail",
            Self::Raw => "SendRawEmail",
            Self::Templated => "SendTemplatedEmail",
        }
    }

    /// The fields that carry a well-formed send from `source` to `recipients` on this path,
    /// which a row then adds its own parameter to.
    fn fields(self, source: &str, recipients: &[&str]) -> Vec<Field> {
        match self {
            Self::Simple => {
                let mut fields = vec![
                    field("Source", source),
                    field("Message.Subject.Data", "Quarterly report"),
                    field("Message.Body.Text.Data", "See attached."),
                ];
                fields.extend(to_addresses(recipients));
                fields
            }
            Self::Raw => vec![raw_data(&raw_message(source, &recipients.join(", ")))],
            Self::Templated => {
                let mut fields = vec![
                    field("Source", source),
                    field("Template", TEMPLATE),
                    field("TemplateData", "{}"),
                ];
                fields.extend(to_addresses(recipients));
                fields
            }
        }
    }
}

/// `Destination.ToAddresses.member.N` for each address, which is how a recipient list
/// reaches an awsQuery request of the non-raw sends.
///
/// `Destination` is `@required`, so it has to be on the wire even when it names nobody: the
/// bare list key carries the member with no elements, which is how a caller asks SES to
/// send to nobody.
fn to_addresses(addresses: &[&str]) -> Vec<Field> {
    if addresses.is_empty() {
        return vec![field("Destination.ToAddresses", "")];
    }
    addresses
        .iter()
        .enumerate()
        .map(|(index, address)| {
            field(
                format!("Destination.ToAddresses.member.{}", index + 1),
                *address,
            )
        })
        .collect()
}

/// `Destinations.member.N` for each address, the raw send's own recipient list.
fn destinations(addresses: &[&str]) -> Vec<Field> {
    addresses
        .iter()
        .enumerate()
        .map(|(index, address)| field(format!("Destinations.member.{}", index + 1), *address))
        .collect()
}

/// `Tags.member.1`, the one tag a row stamps its message with.
fn tag(name: &str, value: &str) -> Vec<Field> {
    vec![
        field("Tags.member.1.Name", name),
        field("Tags.member.1.Value", value),
    ]
}

/// The ARN of the SES identity `identity` of this account in the Region every request here
/// is scoped to (`arn:aws:ses:<region>:<account>:identity/<name>`).
fn identity_arn(identity: &str) -> String {
    format!("arn:aws:ses:{REGION}:{}:identity/{identity}", account())
}

/// An emulator whose account has verified [`SENDER`] and holds the template the templated
/// path renders, with production access so no row is weighed on its recipients as well (the
/// sandbox's own gate is `ses_sandbox_destination_gate.rs`).
async fn emulator_ready() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let (router, engine) = emulator_and_engine();
    grant_production_access(&engine);
    verify(&router, &engine, SENDER).await;
    let (status, body) = call(
        &router,
        "CreateTemplate",
        &[
            field("Template.TemplateName", TEMPLATE),
            field("Template.SubjectPart", "Quarterly report"),
            field("Template.TextPart", "See attached."),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case CreateTemplate: expected 200, got {status} with {body}"
    );
    (router, engine)
}

/// Ask for `identity`'s verification and settle the store past the span that request leaves
/// the record pending for: these cases are about the parameters of a send, not about the
/// span (`settle_verifications`).
async fn verify(router: &MultiServiceRouter, engine: &Arc<engine::InMemoryEngine>, identity: &str) {
    let (action, member) = if identity.contains('@') {
        ("VerifyEmailIdentity", "EmailAddress")
    } else {
        ("VerifyDomainIdentity", "Domain")
    };
    let (status, body) = call(router, action, &[field(member, identity)]).await;
    assert_eq!(
        status, 200,
        "case verify {identity:?}: expected 200, got {status} with {body}"
    );
    settle_verifications(engine);
}

/// One call of `action` carrying `fields`, as `(status, code, message)`: the refusal's
/// envelope, or the status alone for a send that was accepted.
async fn sent(
    router: &MultiServiceRouter,
    action: &str,
    fields: &[Field],
) -> (u16, Option<String>, Option<String>) {
    let (status, body) = call(router, action, fields).await;
    let (code, message) = error_envelope(&body);
    (status, code, message)
}

/// Assert that the call of `action` carrying `fields` is refused with the parameter fault
/// stating `expected`.
async fn refuses(
    router: &MultiServiceRouter,
    action: &str,
    case: &str,
    fields: &[Field],
    expected: &str,
) {
    let (status, code, message) = sent(router, action, fields).await;
    assert_eq!(
        (status, code.as_deref(), message.as_deref()),
        (400, Some(INVALID_PARAMETER_VALUE), Some(expected)),
        "case {case:?} through {action}: expected 400 {INVALID_PARAMETER_VALUE} / {expected:?}, \
         got {status} / {code:?} / {message:?}"
    );
}

/// Assert that the call of `action` carrying `fields` was ACCEPTED, and answered a message
/// id.
async fn accepts(router: &MultiServiceRouter, action: &str, case: &str, fields: &[Field]) {
    let (status, body) = call(router, action, fields).await;
    assert_eq!(
        status, 200,
        "case {case:?} through {action}: expected the send to be accepted, got {status} with \
         {body}"
    );
    assert!(
        element(&body, "MessageId").is_some_and(|id| !id.is_empty()),
        "case {case:?} through {action}: expected the accepted send to answer a message id, got \
         {body}"
    );
}

/// `GetSendQuota`'s `SentLast24Hours`, which is DERIVED from the send log: how a case reads
/// back what the accepted sends wrote, and what a refused send must leave alone.
async fn sent_last_24_hours(router: &MultiServiceRouter) -> f64 {
    let (status, body) = call(router, "GetSendQuota", &[]).await;
    assert_eq!(
        status, 200,
        "case GetSendQuota: expected 200, got {status} with {body}"
    );
    let text = element(&body, "SentLast24Hours")
        .unwrap_or_else(|| panic!("case GetSendQuota: expected SentLast24Hours, got {body}"));
    text.parse::<f64>()
        .unwrap_or_else(|_| panic!("case GetSendQuota: expected a number, got {text:?}"))
}

#[tokio::test]
async fn a_message_tag_outside_the_documented_form_is_a_parameter_fault_on_every_send_path() {
    let (router, _engine) = emulator_ready().await;

    // `MessageTag$Name` and `MessageTag$Value` document one form for a tag: "Contain only
    // ASCII letters (a-z, A-Z), numbers (0-9), underscores (_), or dashes (-)" and "Contain
    // 256 characters or fewer"
    // (`smithy_query(query="doc",shape="MessageTag",member="Name")`, and the same for
    // `Value`). A value admits the two marks of an address besides, which is what SES's own
    // refusal for a value enumerates. The rows span: which member carries the defect, which
    // character is outside the set, the 256-character ceiling at the bound and one past it,
    // and a value stated empty.
    let at_the_ceiling = "n".repeat(256);
    let past_the_ceiling = "n".repeat(257);
    let rows: Vec<(&str, &str, &str, Option<String>)> = vec![
        (
            "a tag name carrying a space",
            "campaign id",
            "spring",
            Some(
                "Invalid tag name <campaign id>: only alphanumeric ASCII characters, '_',  '-' \
                 are allowed."
                    .to_string(),
            ),
        ),
        (
            "a tag name carrying a mark the set does not admit",
            "batch#9",
            "spring",
            Some(
                "Invalid tag name <batch#9>: only alphanumeric ASCII characters, '_',  '-' are \
                 allowed."
                    .to_string(),
            ),
        ),
        (
            "a tag name carrying a non-ASCII letter",
            "kampagné",
            "spring",
            Some(
                "Invalid tag name <kampagné>: only alphanumeric ASCII characters, '_',  '-' are \
                 allowed."
                    .to_string(),
            ),
        ),
        (
            "a tag value carrying a space",
            "campaign",
            "spring sale",
            Some(
                "Invalid tag value <spring sale>: only alphanumeric ASCII characters, '_',  '-' \
                 , '.', '@' are allowed."
                    .to_string(),
            ),
        ),
        (
            "a tag value carrying a non-ASCII letter",
            "campaign",
            "vår",
            Some(
                "Invalid tag value <vår>: only alphanumeric ASCII characters, '_',  '-' , '.', \
                 '@' are allowed."
                    .to_string(),
            ),
        ),
        (
            "a tag name one character past the ceiling",
            &past_the_ceiling,
            "spring",
            Some("Tag name cannot exceed 256 characters.".to_string()),
        ),
        (
            "a tag value one character past the ceiling",
            "campaign",
            &past_the_ceiling,
            Some("Tag value cannot exceed 256 characters.".to_string()),
        ),
        (
            "a tag name at the 256-character ceiling",
            &at_the_ceiling,
            "spring",
            None,
        ),
        (
            "a tag value at the 256-character ceiling",
            "campaign",
            &at_the_ceiling,
            None,
        ),
        (
            "a tag name and value the form admits",
            "campaign_id-7",
            "spring.sale@example.com",
            None,
        ),
        ("a tag value stated empty", "campaign", "", None),
    ];

    for path in EVERY_PATH {
        for (case, name, value, expected) in &rows {
            let mut fields = path.fields(UNVERIFIED_SENDER, &[RECIPIENT]);
            match expected {
                // The defect is answered even though the sender of this send is one the
                // account has not verified: the tags are the REQUEST's own form.
                Some(expected) => {
                    fields.extend(tag(name, value));
                    refuses(&router, path.action(), case, &fields, expected).await;
                }
                // A tag set the form admits reaches the gates on the account, so the same
                // send is accepted from the verified sender.
                None => {
                    let mut fields = path.fields(SENDER, &[RECIPIENT]);
                    fields.extend(tag(name, value));
                    accepts(&router, path.action(), case, &fields).await;
                }
            }
        }
    }
}

#[tokio::test]
async fn two_tags_of_one_name_are_a_parameter_fault() {
    let (router, _engine) = emulator_ready().await;

    // A tag's name names ONE characteristic of the message, so a second tag of the same
    // name states a second value for it: that is no tag set, whatever each value is.
    let repeated = vec![
        field("Tags.member.1.Name", "campaign"),
        field("Tags.member.1.Value", "spring"),
        field("Tags.member.2.Name", "campaign"),
        field("Tags.member.2.Value", "summer"),
    ];
    for path in EVERY_PATH {
        let mut fields = path.fields(UNVERIFIED_SENDER, &[RECIPIENT]);
        fields.extend(repeated.clone());
        refuses(
            &router,
            path.action(),
            "one tag name carrying two values",
            &fields,
            "Duplicate tag <campaign>",
        )
        .await;
    }

    // Two tags of DIFFERENT names are a tag set, and the send carrying them is accepted.
    let mut fields = Path::Simple.fields(SENDER, &[RECIPIENT]);
    fields.extend(vec![
        field("Tags.member.1.Name", "campaign"),
        field("Tags.member.1.Value", "spring"),
        field("Tags.member.2.Name", "segment"),
        field("Tags.member.2.Value", "new"),
    ]);
    accepts(
        &router,
        Path::Simple.action(),
        "two tags of different names",
        &fields,
    )
    .await;
}

#[tokio::test]
async fn an_address_that_names_no_mailbox_is_a_parameter_fault_in_every_address_field() {
    let (router, _engine) = emulator_ready().await;

    // "If a recipient email address is invalid (that is, it is not in the format
    // UserName@[SubDomain.]Domain.TopLevelDomain), the entire message is rejected"
    // (`SendEmail`'s own documentation), and `SendEmail$Source` states the character set:
    // "the email address string must be 7-bit ASCII". SES reads an address with the RFC
    // 5322 reader of its mail stack, which reports the defect it found rather than the
    // value it found it in. The rows span the classes of defect one value can have.
    let defects: &[(&str, &str, &str)] = &[
        ("no domain at all", "nobody", "Missing final '@domain'"),
        ("nothing before the @", "@example.net", "Missing local name"),
        ("nothing after the @", "nobody@", "Missing domain"),
        (
            "a space in the mailbox name",
            "no body@example.net",
            "Local address contains control or whitespace",
        ),
        (
            "a comma in the mailbox name",
            "no,body@example.net",
            "Local address contains illegal character",
        ),
        (
            "a leading dot in the mailbox name",
            ".nobody@example.net",
            "Local address starts with dot",
        ),
        (
            "a trailing dot in the mailbox name",
            "nobody.@example.net",
            "Local address ends with dot",
        ),
        (
            "a doubled dot in the mailbox name",
            "no..body@example.net",
            "Local address contains dot-dot",
        ),
        (
            "a space in the domain",
            "nobody@exam ple.net",
            "Domain contains control or whitespace",
        ),
        (
            "an underscore in the domain",
            "nobody@exam_ple.net",
            "Domain contains illegal character",
        ),
        (
            "a doubled dot in the domain",
            "nobody@example..net",
            "Domain contains dot-dot",
        ),
        (
            "a domain with no top-level label",
            "nobody@localhost",
            "Illegal address",
        ),
    ];

    for (case, malformed, defect) in defects {
        // Every address field of a non-raw send is read against that one form: the address
        // it is sent from, each of the three recipient lines, the addresses replies go to
        // and the address feedback is forwarded to.
        let mut rows: Vec<(String, Vec<Field>)> = Vec::new();
        for (member, line) in [
            ("Destination.ToAddresses", "ToAddresses"),
            ("Destination.CcAddresses", "CcAddresses"),
            ("Destination.BccAddresses", "BccAddresses"),
        ] {
            let mut fields = Path::Simple.fields(UNVERIFIED_SENDER, &[]);
            fields.push(field(format!("Destination.{line}.member.1"), *malformed));
            rows.push((format!("{case} in {member}"), fields));
        }
        let mut source = Path::Simple.fields(malformed, &[RECIPIENT]);
        source.push(field("ReturnPath", SENDER));
        rows.push((format!("{case} in Source"), source));
        let mut reply_to = Path::Simple.fields(UNVERIFIED_SENDER, &[RECIPIENT]);
        reply_to.push(field("ReplyToAddresses.member.1", *malformed));
        rows.push((format!("{case} in ReplyToAddresses"), reply_to));
        let mut return_path = Path::Simple.fields(UNVERIFIED_SENDER, &[RECIPIENT]);
        return_path.push(field("ReturnPath", *malformed));
        rows.push((format!("{case} in ReturnPath"), return_path));

        for (row, fields) in &rows {
            refuses(&router, Path::Simple.action(), row, fields, defect).await;
        }

        // The raw send states its sender and its recipients in its own PARAMETERS too —
        // `Source` overrides the message's `From` line and `Destinations` its recipient
        // lines — and each is read against the same form.
        refuses(
            &router,
            Path::Raw.action(),
            &format!("{case} in Source"),
            &[
                raw_data(&raw_message(SENDER, RECIPIENT)),
                field("Source", *malformed),
            ],
            defect,
        )
        .await;
        let mut with_destinations = vec![raw_data(&raw_message(SENDER, RECIPIENT))];
        with_destinations.extend(destinations(&[malformed]));
        refuses(
            &router,
            Path::Raw.action(),
            &format!("{case} in Destinations"),
            &with_destinations,
            defect,
        )
        .await;
    }

    // No refused send reached the send log the quota is derived from.
    let counted = sent_last_24_hours(&router).await;
    assert_eq!(
        counted, 0.0,
        "case after the refusals: expected an untouched send log, got {counted}"
    );
}

#[tokio::test]
async fn the_recipient_ceiling_is_a_parameter_fault_at_one_past_the_published_count() {
    let (router, _engine) = emulator_ready().await;

    // "The message may not include more than 50 recipients, across the To:, CC: and BCC:
    // fields" (`SendEmail`'s own documentation, `MAX_RECIPIENTS`). Driven at the published
    // count and one past it, on each path and from each place the recipients come from.
    let addresses: Vec<String> = (0..=MAX_RECIPIENTS)
        .map(|index| format!("r{index}@example.net"))
        .collect();
    let addresses: Vec<&str> = addresses.iter().map(String::as_str).collect();
    let past = format!("Recipient count exceeds {MAX_RECIPIENTS}.");

    for path in EVERY_PATH {
        accepts(
            &router,
            path.action(),
            &format!("exactly {MAX_RECIPIENTS} recipients"),
            &path.fields(SENDER, &addresses[..MAX_RECIPIENTS]),
        )
        .await;
        refuses(
            &router,
            path.action(),
            &format!("{} recipients", MAX_RECIPIENTS + 1),
            &path.fields(UNVERIFIED_SENDER, &addresses),
            &past,
        )
        .await;
    }

    // The raw send's `Destinations` parameter is the recipient set when the request carries
    // one, so the ceiling is read over it as well.
    let mut listed = vec![raw_data(&raw_message(SENDER, RECIPIENT))];
    listed.extend(destinations(&addresses));
    refuses(
        &router,
        Path::Raw.action(),
        &format!("{} addresses in Destinations", MAX_RECIPIENTS + 1),
        &listed,
        &past,
    )
    .await;

    // Only the three accepted sends reached the send log, each counting every recipient.
    let counted = sent_last_24_hours(&router).await;
    assert_eq!(
        counted,
        (EVERY_PATH.len() * MAX_RECIPIENTS) as f64,
        "case after the accepted sends: expected every recipient of each counted, got {counted}"
    );
}

#[tokio::test]
async fn a_send_that_states_no_sender_or_no_recipient_names_the_missing_header() {
    let (router, _engine) = emulator_ready().await;

    // "The message must include at least one recipient email address. The recipient address
    // can be a To: address, a CC: address, or a BCC: address", and for a message the caller
    // composed itself, "if you do not provide a value for this parameter, you must specify
    // a 'From' address in the raw text of the message" (`SendRawEmailRequest$Source`): each
    // is a header the message has to carry, and its absence is reported as that.
    for path in EVERY_PATH {
        let fields = match path {
            // A raw message with no recipient line at all, and no `Destinations` beside it.
            Path::Raw => vec![raw_data(
                "From: sender@example.com\r\nSubject: To nobody\r\n\r\nBody.\r\n",
            )],
            _ => path.fields(UNVERIFIED_SENDER, &[]),
        };
        refuses(
            &router,
            path.action(),
            "no recipient at all",
            &fields,
            "Missing required header 'To'.",
        )
        .await;
    }

    // The rows differ in what stands in for the `From` line of a raw message: nothing at
    // all, a line stated empty, and a line carrying only a display name.
    for (case, headers) in [
        ("no From line at all", format!("To: {RECIPIENT}\r\n")),
        ("an empty From line", format!("From: \r\nTo: {RECIPIENT}\r\n")),
        (
            "a From line carrying only a display name",
            format!("From: \"Ops Team\"\r\nTo: {RECIPIENT}\r\n"),
        ),
    ] {
        let raw = format!("{headers}Subject: Nobody sent this\r\n\r\nBody.\r\n");
        refuses(
            &router,
            Path::Raw.action(),
            case,
            &[raw_data(&raw)],
            "Missing required header 'From'.",
        )
        .await;
    }
}

#[tokio::test]
async fn an_identity_arn_member_must_name_an_ses_identity_of_this_account() {
    let (router, _engine) = emulator_ready().await;

    // `SourceArn`, `FromArn` and `ReturnPathArn` are "used only for sending authorization":
    // each "is the ARN of the identity that is associated with the sending authorization
    // policy" (`smithy_query(query="operation",operation="SendEmail")` lists the two the
    // non-raw sends carry, and `SendRawEmail` the three), so each names an SES identity of
    // this account. The rows span the ways a value names none: no ARN at all, another
    // vendor's resource, another resource of this service, an ARN naming no identity, and
    // another account's and another Region's identity.
    let candidates: Vec<(&str, String)> = vec![
        (
            "a value that is no ARN at all",
            "not-an-identity-arn".to_string(),
        ),
        (
            "an ARN of another vendor",
            format!("arn:aws:sns:{REGION}:{}:identity/example.com", account()),
        ),
        (
            "an ARN naming another resource of this service",
            format!(
                "arn:aws:ses:{REGION}:{}:configuration-set/marketing",
                account()
            ),
        ),
        (
            "an identity ARN naming no identity",
            format!("arn:aws:ses:{REGION}:{}:identity/", account()),
        ),
        (
            "an identity ARN of another account",
            format!("arn:aws:ses:{REGION}:210987654321:identity/example.com"),
        ),
        (
            "an identity ARN of another Region",
            format!("arn:aws:ses:eu-west-1:{}:identity/example.com", account()),
        ),
    ];

    for (case, arn) in &candidates {
        // The non-raw sends carry two ARN members, each reported under the name SES gives
        // the address it authorizes: a `Source` IS the From address of the message SES
        // composes for it, and a `ReturnPath` is the Return-Path.
        for path in [Path::Simple, Path::Templated] {
            let mut by_source = path.fields(UNVERIFIED_SENDER, &[RECIPIENT]);
            by_source.push(field("SourceArn", arn));
            refuses(
                &router,
                path.action(),
                &format!("{case} in SourceArn"),
                &by_source,
                &format!("The From ARN <{arn}> is not a valid SES identity."),
            )
            .await;

            let mut by_return_path = path.fields(UNVERIFIED_SENDER, &[RECIPIENT]);
            by_return_path.push(field("ReturnPath", SENDER));
            by_return_path.push(field("ReturnPathArn", arn));
            refuses(
                &router,
                path.action(),
                &format!("{case} in ReturnPathArn"),
                &by_return_path,
                &format!("The Return Path ARN <{arn}> is not a valid SES identity."),
            )
            .await;
        }

        // The raw send carries a third member, and may state each of them in the message's
        // own X-header instead: "you can pass optional parameters SourceArn, FromArn,
        // and/or ReturnPathArn, or you can include the following X-headers in the header of
        // your raw email: X-SES-SOURCE-ARN X-SES-FROM-ARN X-SES-RETURN-PATH-ARN."
        for (member, header, named) in [
            ("SourceArn", "X-SES-SOURCE-ARN", "Source"),
            ("FromArn", "X-SES-FROM-ARN", "From"),
            ("ReturnPathArn", "X-SES-RETURN-PATH-ARN", "Return Path"),
        ] {
            let expected = format!("The {named} ARN <{arn}> is not a valid SES identity.");
            refuses(
                &router,
                Path::Raw.action(),
                &format!("{case} in the {member} parameter"),
                &[
                    raw_data(&raw_message(SENDER, RECIPIENT)),
                    field(member, arn),
                ],
                &expected,
            )
            .await;
            let raw = format!(
                "From: {SENDER}\r\nTo: {RECIPIENT}\r\nReturn-Path: {SENDER}\r\n{header}: {arn}\
                 \r\nSubject: Authorized\r\n\r\nBody.\r\n"
            );
            refuses(
                &router,
                Path::Raw.action(),
                &format!("{case} in the {header} header"),
                &[raw_data(&raw)],
                &expected,
            )
            .await;
        }
    }
}

#[tokio::test]
async fn an_identity_arn_must_cover_the_address_it_authorizes() {
    let (router, engine) = emulator_ready().await;

    // An ARN authorizes ONE address of the send, so the identity it names has to be that
    // address's own identity or a domain the address sits in — a verified domain covers the
    // mailboxes of it and of its subdomains. The rows span both relations and the ways an
    // ARN names some other identity: another mailbox of the same domain, a SUBdomain of the
    // address's domain (which does not contain the address), and another domain entirely.
    let rows: &[(&str, &str, &str, bool)] = &[
        (
            "the address's own identity",
            "nobody@example.org",
            "nobody@example.org",
            true,
        ),
        (
            "the address's domain",
            "nobody@example.org",
            "example.org",
            true,
        ),
        (
            "a parent domain of the address's domain",
            "nobody@mail.corp.example.org",
            "example.org",
            true,
        ),
        (
            "another mailbox of the same domain",
            "nobody@example.org",
            "other@example.org",
            false,
        ),
        (
            "a subdomain of the address's domain",
            "nobody@example.org",
            "mail.example.org",
            false,
        ),
        (
            "another domain entirely",
            "nobody@example.org",
            "example.net",
            false,
        ),
    ];

    for (case, source, arn_identity, covers) in rows {
        let arn = identity_arn(arn_identity);
        let mut fields = Path::Simple.fields(source, &[RECIPIENT]);
        fields.push(field("SourceArn", &arn));
        if *covers {
            // The ARN covers the address, so the parameter stage lets the send through and
            // the send is weighed on the identity the ARN names. The account has verified
            // no such identity here, so the modelled refusal follows — naming the identity
            // AS THE REQUEST NAMED IT, which is the ARN and not the address.
            let (status, code, message) = sent(&router, Path::Simple.action(), &fields).await;
            assert_eq!(
                (status, code.as_deref(), message.as_deref()),
                (
                    400,
                    Some(MESSAGE_REJECTED),
                    Some(
                        format!(
                            "Email address is not verified. The following identities failed the \
                             check in region {}: {arn}",
                            REGION.to_uppercase()
                        )
                        .as_str()
                    )
                ),
                "case {case:?}: expected the modelled {MESSAGE_REJECTED} naming the ARN the \
                 request supplied, got {status} / {code:?} / {message:?}"
            );
        } else {
            refuses(
                &router,
                Path::Simple.action(),
                case,
                &fields,
                &format!("The address '{source}' does not align with the given ARN '{arn}'."),
            )
            .await;
        }
    }

    // And an ARN naming an identity the account HAS verified, covering the address it
    // authorizes, is a send the account may make: the DOMAIN is verified here, and the
    // mailbox under it is not an identity of its own.
    verify(&router, &engine, "authorized.example").await;
    let arn = identity_arn("authorized.example");
    let mut fields = Path::Simple.fields("delegate@authorized.example", &[RECIPIENT]);
    fields.push(field("SourceArn", &arn));
    accepts(
        &router,
        Path::Simple.action(),
        "an ARN naming a verified domain the address sits in",
        &fields,
    )
    .await;
}

#[tokio::test]
async fn a_parameter_fault_is_answered_ahead_of_every_gate_on_the_account() {
    let (router, _engine) = emulator_ready().await;

    // The gates on what the ACCOUNT holds each answer a WELL-FORMED request: its
    // account-wide sending pause, a configuration set it does not hold, and the
    // verification of the identity the send is from. A request whose own parameters are
    // malformed never reaches them.
    let (status, body) = call(
        &router,
        "UpdateAccountSendingEnabled",
        &[field("Enabled", "false")],
    )
    .await;
    assert_eq!(
        status, 200,
        "case UpdateAccountSendingEnabled: expected 200, got {status} with {body}"
    );

    let paused_account_fields = |tag_name: &str| {
        let mut fields = Path::Simple.fields(UNVERIFIED_SENDER, &[RECIPIENT]);
        fields.push(field("ConfigurationSetName", "no-such-set"));
        fields.extend(tag(tag_name, "spring"));
        fields
    };

    // The control: the same send with a tag the form admits is refused for the account's
    // own state, so those gates really would have fired.
    let (status, code, _) = sent(
        &router,
        Path::Simple.action(),
        &paused_account_fields("campaign"),
    )
    .await;
    assert_eq!(
        (status, code.as_deref()),
        (400, Some("AccountSendingPausedException")),
        "case a well-formed send while sending is paused: expected the account's own gate to \
         answer it, got {status} / {code:?}"
    );

    // And with a malformed tag it is the PARAMETER that is reported, though the paused
    // account, the unknown configuration set and the unverified sender are all still there.
    refuses(
        &router,
        Path::Simple.action(),
        "a malformed tag beside a paused account, an unknown set and an unverified sender",
        &paused_account_fields("campaign id"),
        "Invalid tag name <campaign id>: only alphanumeric ASCII characters, '_',  '-' are \
         allowed.",
    )
    .await;

    // Nothing either refusal did reached the send log the quota is derived from.
    let counted = sent_last_24_hours(&router).await;
    assert_eq!(
        counted, 0.0,
        "case after the refusals: expected an untouched send log, got {counted}"
    );
}
