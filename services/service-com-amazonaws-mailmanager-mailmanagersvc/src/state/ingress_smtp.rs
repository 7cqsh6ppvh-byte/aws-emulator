// SPDX-License-Identifier: CC0-1.0

//! The SMTP conversation an ingress endpoint's socket serves: the wire a sender delivers mail
//! over.
//!
//! An ingress endpoint is the address Mail Manager RECEIVES mail at, so the protocol spoken at
//! the address it publishes is SMTP (RFC 5321) — the greeting, `EHLO`, the `STARTTLS`
//! negotiation (RFC 3207), the `AUTH` exchange (RFC 4954) an authenticated endpoint admits a
//! sender by, the `MAIL FROM`/`RCPT TO` envelope and the `DATA` document. The server half is
//! written here, over the connection the core hands this handler: the core owns the socket, the
//! bind interface, the port range, the TLS, the handshake deadline, the idle timeout and the
//! connection caps, and this module owns nothing but what is said on the connection.
//!
//! WHAT THE CONVERSATION DECIDES is the control plane's, read out of this service's own store
//! on every decision rather than captured when the socket was opened:
//!
//! * an endpoint that is not `ACTIVE` — still provisioning, or gone — serves no mail at all
//!   (`421`), so the address is answered only while a read of the endpoint publishes it;
//! * an endpoint whose `TlsPolicy` is `REQUIRED` or `FIPS` takes no envelope in the clear
//!   (`530`), and one whose policy is `OPTIONAL` does, which is the one `TlsPolicy` value
//!   "under which no sender is refused for the TLS it offers" ([`super::DEFAULT_TLS_POLICY`]);
//! * an `AUTH` endpoint takes no envelope from an unauthenticated sender (`530`), and admits
//!   one whose user name is the `IngressPointId` and whose password is the `SmtpPassword` the
//!   endpoint was created with ([`super::IngressPointRecord::smtp_password_admits`]) — compared
//!   against the stored DIGEST, because the password itself is `@sensitive` and is kept
//!   nowhere;
//! * every `RCPT TO` is decided by the endpoint's TRAFFIC POLICY
//!   ([`super::traffic_policy_decision`]), which is the decision AWS answers an unauthorised
//!   recipient with `550` and [`DELIVERY_NOT_AUTHORIZED`];
//! * an accepted `DATA` is handed to the endpoint's RULE SET
//!   ([`super::rule_set_execution::deliver_message`]), which is what archives the message.
//!
//! BOUNDED, because a sender chooses what it sends: one line is at most [`MAX_LINE_BYTES`], one
//! session says at most [`MAX_COMMANDS`] commands and names at most [`MAX_RECIPIENTS`]
//! recipients per message, and one message is at most [`MAX_MESSAGE_BYTES`] — beyond which the
//! sender is refused and the connection closed, rather than this process buffering a document of
//! a sender's choosing. The store guard is taken per decision and released before the next read
//! of the connection, so no lock is ever held across an await.

use std::future::Future;
use std::pin::Pin;

use ::emulator_server::{ListenerConn, NativeHandler, TlsUpgrader};
use ::tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

use super::received_message::DeliveredMessage;
use super::traffic_policy_decision::{self, RecipientVerdict};
use super::*;

/// How AWS words the refusal of a recipient the endpoint's traffic policy does not admit: the
/// enhanced status code and the text, with no variable part — the sender is told the delivery is
/// not authorised and nothing about the policy that refused it.
///
/// Recorded behaviour (the behavioral corpus `simparity-behavioral-aws-v1`, check
/// `mailmanager.traffic-policy-deny-rejects-rcpt-to-a-matching-recipient`), carried by the
/// `550` reply RFC 5321 section 3.3 gives a rejected `RCPT TO`.
pub const DELIVERY_NOT_AUTHORIZED: &str = "5.7.1 Delivery not authorized, message refused";

/// The most bytes one command line may carry, including its terminator.
///
/// RFC 5321 section 4.5.3.1.4 sets the maximum command line at 512 octets and section 4.5.3.1.6
/// the maximum text line at 1000; this allows more than either, so a long `RCPT TO` address or
/// a long header line is served, and refuses the sender that never terminates a line at all.
pub const MAX_LINE_BYTES: usize = 4 * 1024;

/// The most commands one session may say before the server closes it.
///
/// A session is a conversation, not a channel to hold open: this is far more than a sender
/// delivering mail needs and small enough that one connection cannot keep this process
/// answering a sender's commands without limit. CHOSEN, like the other guards of this plane.
pub const MAX_COMMANDS: usize = 256;

/// The most recipients one message may name, past which a further `RCPT TO` is refused with
/// `452` — the reply RFC 5321 section 4.5.3.1.10 gives a server that "cannot accept more
/// recipients", whose own minimum is 100.
pub const MAX_RECIPIENTS: usize = 100;

/// The most bytes one message may carry, which the greeting advertises as the `SIZE` extension's
/// value (RFC 1870).
///
/// A resource guard this emulator OWNS rather than an AWS-published limit: the document is
/// buffered in this process's heap while the rule set runs over it, so the ceiling is what one
/// delivery may buffer. A traffic policy's own `MaxMessageSizeBytes`, where it names one, is
/// applied on top of this ([`traffic_policy_decision::admits_message_size`]).
pub const MAX_MESSAGE_BYTES: usize = 1024 * 1024;

/// The SMTP conversation of ONE ingress endpoint, as the core's listener serves it.
///
/// Holds this service's store and the endpoint's id, so every decision is read out of the
/// control plane as it stands when the sender asks — not out of what the endpoint looked like
/// when its socket was opened.
pub struct IngressSmtp {
    state: ::engine::ServiceState<ComAmazonawsMailmanagerMailmanagersvcState>,
    ingress_point_id: String,
    /// The core's own TLS server, lent to this plaintext socket so a `STARTTLS` negotiation — and
    /// a client that opens the connection with a TLS handshake instead — is terminated by the
    /// core rather than here. `None` where this emulator has none prepared, and `STARTTLS` is
    /// then answered as the unavailable extension it is.
    upgrader: Option<TlsUpgrader>,
}

impl IngressSmtp {
    /// The conversation served for the endpoint `ingress_point_id` of `state`.
    pub fn new(
        state: ::engine::ServiceState<ComAmazonawsMailmanagerMailmanagersvcState>,
        ingress_point_id: String,
        upgrader: Option<TlsUpgrader>,
    ) -> Self {
        Self {
            state,
            ingress_point_id,
            upgrader,
        }
    }
}

/// Written by hand rather than derived: neither the store handle nor the core's TLS server
/// carries `Debug`, and what is diagnosable about this handler is which endpoint it serves.
impl std::fmt::Debug for IngressSmtp {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("IngressSmtp")
            .field("ingress_point_id", &self.ingress_point_id)
            .finish_non_exhaustive()
    }
}

impl NativeHandler for IngressSmtp {
    /// One call per accepted connection. The handles are cloned into the connection's own
    /// future, which is what the core's `'static` handler contract asks for.
    fn serve(&self, conn: ListenerConn) -> Pin<Box<dyn Future<Output = ()> + Send>> {
        let state = self.state.clone();
        let ingress_point_id = self.ingress_point_id.clone();
        let upgrader = self.upgrader.clone();
        Box::pin(async move {
            if let Err(error) = serve_session(state, ingress_point_id, upgrader, conn).await {
                // A sender that dropped the connection, or a write that could not be made, ends
                // the session and takes nothing else with it.
                ::tracing::debug!(%error, "an SMTP session on an ingress endpoint ended early");
            }
        })
    }
}

/// What one session knows about itself.
#[derive(Debug, Default)]
struct Session {
    /// The name the sender greeted with, which `Envelope$Helo` reports.
    helo: Option<String>,
    /// Whether the sender has authenticated on this session.
    authenticated: bool,
    /// Whether the session is encrypted now.
    encrypted: bool,
    /// The `MAIL FROM` of the message being sent, and the recipients admitted for it.
    mail_from: Option<String>,
    recipients: Vec<String>,
}

impl Session {
    /// Forget the message being sent, which `RSET`, a completed `DATA` and a fresh `MAIL FROM`
    /// all do (RFC 5321 section 4.1.1.5).
    fn reset_transaction(&mut self) {
        self.mail_from = None;
        self.recipients.clear();
    }
}

/// Serve one connection to an ingress endpoint's address until the sender quits, the session
/// bound is reached, or the connection ends.
async fn serve_session(
    state: ::engine::ServiceState<ComAmazonawsMailmanagerMailmanagersvcState>,
    ingress_point_id: String,
    upgrader: Option<TlsUpgrader>,
    conn: ListenerConn,
) -> std::io::Result<()> {
    // SMTP is a GREETING-FIRST protocol: the server speaks before the client does, so the
    // connection is read as it stands and the encryption is negotiated IN BAND, with `STARTTLS`
    // over this same conversation (RFC 3207) — which is how a submission to port 587 is
    // encrypted. A session is therefore never encrypted from its first byte, which is what the
    // `TLS_WRAPPED` rule attribute asks about.
    let mut wire = Wire::new(conn);
    let mut session = Session::default();

    // The endpoint as it stands now: an address whose endpoint is not receiving mail answers no
    // conversation at all.
    let Some(endpoint) = endpoint_facts(&state, &ingress_point_id) else {
        wire.reply(421, SERVICE_NOT_AVAILABLE).await?;
        return Ok(());
    };
    wire.reply(220, &format!("{} ESMTP MailManager", endpoint.greeting_name))
        .await?;

    let mut commands = 0usize;
    loop {
        let line = match wire.read_line().await? {
            Line::Text(line) => line,
            Line::TooLong => {
                wire.reply(500, LINE_TOO_LONG).await?;
                return Ok(());
            }
            Line::Closed => return Ok(()),
        };
        commands = commands.saturating_add(1);
        if commands > MAX_COMMANDS {
            wire.reply(421, TOO_MANY_COMMANDS).await?;
            return Ok(());
        }
        let (verb, rest) = split_command(&line);
        let verb = verb.to_ascii_uppercase();
        match verb.as_str() {
            "EHLO" | "HELO" => {
                session.helo = (!rest.is_empty()).then(|| rest.to_string());
                let Some(endpoint) = endpoint_facts(&state, &ingress_point_id) else {
                    wire.reply(421, SERVICE_NOT_AVAILABLE).await?;
                    return Ok(());
                };
                if verb == "EHLO" {
                    wire.reply_lines(250, &greeting_extensions(&endpoint, &session, &upgrader))
                        .await?;
                } else {
                    wire.reply(250, &endpoint.greeting_name).await?;
                }
            }
            "STARTTLS" => {
                if session.encrypted {
                    wire.reply(503, ALREADY_ENCRYPTED).await?;
                    continue;
                }
                let Some(upgrader) = upgrader.clone() else {
                    wire.reply(454, TLS_UNAVAILABLE).await?;
                    continue;
                };
                wire.reply(220, READY_FOR_TLS).await?;
                // "The client MUST discard any knowledge obtained from the server … and the
                // server MUST discard any knowledge obtained from the client" (RFC 3207 section
                // 4.2): the session starts again on the encrypted connection.
                wire = match wire.upgraded(&upgrader).await {
                    Some(upgraded) => upgraded,
                    None => return Ok(()),
                };
                session = Session {
                    encrypted: true,
                    ..Session::default()
                };
            }
            "AUTH" => {
                let Some(endpoint) = endpoint_facts(&state, &ingress_point_id) else {
                    wire.reply(421, SERVICE_NOT_AVAILABLE).await?;
                    return Ok(());
                };
                if session.authenticated {
                    wire.reply(503, ALREADY_AUTHENTICATED).await?;
                    continue;
                }
                if endpoint.requires_tls && !session.encrypted {
                    wire.reply(530, MUST_ISSUE_STARTTLS).await?;
                    continue;
                }
                match authenticated(&mut wire, rest).await? {
                    Some(presented) => {
                        let admitted = credential_admitted(&state, &ingress_point_id, &presented);
                        if admitted {
                            session.authenticated = true;
                            wire.reply(235, AUTHENTICATION_SUCCEEDED).await?;
                        } else {
                            wire.reply(535, AUTHENTICATION_FAILED).await?;
                        }
                    }
                    None => wire.reply(504, AUTHENTICATION_MECHANISM).await?,
                }
            }
            "MAIL" => {
                let Some(endpoint) = endpoint_facts(&state, &ingress_point_id) else {
                    wire.reply(421, SERVICE_NOT_AVAILABLE).await?;
                    return Ok(());
                };
                if endpoint.requires_tls && !session.encrypted {
                    wire.reply(530, MUST_ISSUE_STARTTLS).await?;
                    continue;
                }
                if endpoint.authenticates_senders && !session.authenticated {
                    wire.reply(530, AUTHENTICATION_REQUIRED).await?;
                    continue;
                }
                let Some(address) = address_parameter(rest, "FROM") else {
                    wire.reply(501, SYNTAX_ERROR_IN_PARAMETERS).await?;
                    continue;
                };
                session.reset_transaction();
                session.mail_from = Some(address);
                wire.reply(250, SENDER_OK).await?;
            }
            "RCPT" => {
                if session.mail_from.is_none() {
                    wire.reply(503, NEED_MAIL_FIRST).await?;
                    continue;
                }
                let Some(address) = address_parameter(rest, "TO") else {
                    wire.reply(501, SYNTAX_ERROR_IN_PARAMETERS).await?;
                    continue;
                };
                if session.recipients.len() >= MAX_RECIPIENTS {
                    wire.reply(452, TOO_MANY_RECIPIENTS).await?;
                    continue;
                }
                match recipient_verdict(&state, &ingress_point_id, &address) {
                    None => {
                        wire.reply(421, SERVICE_NOT_AVAILABLE).await?;
                        return Ok(());
                    }
                    Some(RecipientVerdict::Deny) => {
                        wire.reply(550, DELIVERY_NOT_AUTHORIZED).await?;
                    }
                    Some(RecipientVerdict::Allow) => {
                        session.recipients.push(address);
                        wire.reply(250, RECIPIENT_OK).await?;
                    }
                }
            }
            "DATA" => {
                let Some(mail_from) = session.mail_from.clone() else {
                    wire.reply(503, NEED_MAIL_FIRST).await?;
                    continue;
                };
                if session.recipients.is_empty() {
                    wire.reply(503, NEED_RECIPIENT_FIRST).await?;
                    continue;
                }
                wire.reply(354, START_MAIL_INPUT).await?;
                let raw = match wire.read_message().await? {
                    Document::Complete(raw) => raw,
                    Document::TooLarge => {
                        wire.reply(552, MESSAGE_TOO_LARGE).await?;
                        return Ok(());
                    }
                    Document::Closed => return Ok(()),
                };
                let delivery = DeliveredMessage {
                    ingress_point_id: ingress_point_id.clone(),
                    helo: session.helo.clone(),
                    mail_from,
                    recipients: session.recipients.clone(),
                    raw,
                    over_tls: session.encrypted,
                    // This address serves SUBMISSION, whose encryption is negotiated in band
                    // with `STARTTLS`, so no session of it is encrypted from its first byte.
                    tls_wrapped: false,
                    authenticated: session.authenticated,
                };
                session.reset_transaction();
                match delivered(&state, &delivery) {
                    Delivered::Accepted { archived } => {
                        ::tracing::info!(
                            ingress_point_id = %delivery.ingress_point_id,
                            archived,
                            "an ingress endpoint accepted a message and ran its rule set"
                        );
                        wire.reply(250, MESSAGE_ACCEPTED).await?;
                    }
                    Delivered::TooLarge => {
                        wire.reply(552, MESSAGE_OVER_POLICY_LIMIT).await?;
                    }
                    Delivered::EndpointGone => {
                        wire.reply(421, SERVICE_NOT_AVAILABLE).await?;
                        return Ok(());
                    }
                }
            }
            "RSET" => {
                session.reset_transaction();
                wire.reply(250, RESET_OK).await?;
            }
            "NOOP" => wire.reply(250, NOOP_OK).await?,
            "VRFY" => wire.reply(252, CANNOT_VERIFY).await?,
            "QUIT" => {
                wire.reply(221, CLOSING_CHANNEL).await?;
                return Ok(());
            }
            _ => wire.reply(500, COMMAND_UNRECOGNISED).await?,
        }
    }
}

/// What the conversation needs to know about the endpoint it is serving, read in ONE pass over
/// the store so the guard is released before the next read of the connection.
#[derive(Debug, Clone)]
struct EndpointFacts {
    /// The name the server greets with: the address a read of the endpoint publishes, which is
    /// the address the sender dialled.
    greeting_name: String,
    /// Whether an envelope is taken only over an encrypted session, which the endpoint's
    /// `TlsPolicy` decides.
    requires_tls: bool,
    /// Whether the sender has to authenticate before it may send
    /// ([`super::IngressPointRecord::authenticates_senders`]).
    authenticates_senders: bool,
}

/// The endpoint `ingress_point_id` as it stands, or `None` when it is not receiving mail — one
/// this store no longer holds, one still provisioning, and one whose provisioning assigned no
/// address at all.
fn endpoint_facts(
    state: &::engine::ServiceState<ComAmazonawsMailmanagerMailmanagersvcState>,
    ingress_point_id: &str,
) -> Option<EndpointFacts> {
    let now = now_millis();
    let store = state.lock();
    let endpoint = store.ingress_points.get(ingress_point_id)?;
    if !endpoint.receives_mail(now) {
        return None;
    }
    Some(EndpointFacts {
        greeting_name: endpoint
            .published_a_record(now)
            .unwrap_or_else(|| endpoint.ingress_point_id.clone()),
        // `TlsPolicy` `REQUIRED` and `FIPS` are the two values under which a sender IS refused
        // for the TLS it offers; `OPTIONAL` is the one that refuses nobody (see
        // [`super::DEFAULT_TLS_POLICY`]).
        requires_tls: endpoint.tls_policy != DEFAULT_TLS_POLICY,
        authenticates_senders: endpoint.authenticates_senders(),
    })
}

/// Whether the credential the sender presented admits it to the endpoint: the user name has to
/// be the `IngressPointId` — the account AWS documents an authenticated ingress endpoint's SMTP
/// submission as using — and the password has to be the one the endpoint holds the digest of.
fn credential_admitted(
    state: &::engine::ServiceState<ComAmazonawsMailmanagerMailmanagersvcState>,
    ingress_point_id: &str,
    presented: &PresentedCredential,
) -> bool {
    let store = state.lock();
    let Some(endpoint) = store.ingress_points.get(ingress_point_id) else {
        return false;
    };
    presented.user == endpoint.ingress_point_id
        && endpoint.smtp_password_admits(&presented.password)
}

/// What the endpoint's traffic policy decides about one recipient, or `None` when the endpoint
/// is no longer receiving mail.
fn recipient_verdict(
    state: &::engine::ServiceState<ComAmazonawsMailmanagerMailmanagersvcState>,
    ingress_point_id: &str,
    recipient: &str,
) -> Option<RecipientVerdict> {
    let now = now_millis();
    let store = state.lock();
    let endpoint = store.ingress_points.get(ingress_point_id)?;
    if !endpoint.receives_mail(now) {
        return None;
    }
    // A policy the endpoint names but this store no longer holds admits nobody: the endpoint
    // filters its traffic through a policy, and there is none to filter it through.
    let Some(policy) = store.traffic_policies.get(&endpoint.traffic_policy_id) else {
        return Some(RecipientVerdict::Deny);
    };
    Some(traffic_policy_decision::recipient_verdict(
        &store, policy, recipient,
    ))
}

/// What the endpoint did with an accepted document.
enum Delivered {
    /// The rule set ran; `archived` is how many copies it archived.
    Accepted { archived: usize },
    /// The endpoint's traffic policy names a `MaxMessageSizeBytes` this message is past.
    TooLarge,
    /// The endpoint stopped receiving mail between the envelope and the document.
    EndpointGone,
}

/// Hand one accepted document to the endpoint's rule set.
fn delivered(
    state: &::engine::ServiceState<ComAmazonawsMailmanagerMailmanagersvcState>,
    delivery: &DeliveredMessage,
) -> Delivered {
    let now = now_millis();
    let mut store = state.lock();
    let Some((receives_mail, traffic_policy_id)) = store
        .ingress_points
        .get(&delivery.ingress_point_id)
        .map(|endpoint| (endpoint.receives_mail(now), endpoint.traffic_policy_id.clone()))
    else {
        return Delivered::EndpointGone;
    };
    if !receives_mail {
        return Delivered::EndpointGone;
    }
    let within_policy = store
        .traffic_policies
        .get(&traffic_policy_id)
        .is_none_or(|policy| {
            traffic_policy_decision::admits_message_size(policy, delivery.raw.len())
        });
    if !within_policy {
        return Delivered::TooLarge;
    }
    let outcome = rule_set_execution::deliver_message(&mut store, delivery, now);
    Delivered::Accepted {
        archived: outcome.archived_message_ids.len(),
    }
}

/// The `EHLO` answer's lines: the greeting name and the extensions this conversation serves.
///
/// `STARTTLS` is advertised only while the session is in the clear and the core has TLS to lend
/// (RFC 3207 section 4.2 forbids advertising it on an already-encrypted session), and `AUTH` only
/// by an endpoint that authenticates senders and only where the endpoint's `TlsPolicy` allows the
/// session the sender is on to carry it.
fn greeting_extensions(
    endpoint: &EndpointFacts,
    session: &Session,
    upgrader: &Option<TlsUpgrader>,
) -> Vec<String> {
    let mut lines = vec![endpoint.greeting_name.clone()];
    lines.push(format!("SIZE {MAX_MESSAGE_BYTES}"));
    lines.push("8BITMIME".to_string());
    lines.push("ENHANCEDSTATUSCODES".to_string());
    if !session.encrypted && upgrader.is_some() {
        lines.push("STARTTLS".to_string());
    }
    if endpoint.authenticates_senders && (session.encrypted || !endpoint.requires_tls) {
        lines.push(format!("AUTH {AUTH_PLAIN} {AUTH_LOGIN}"));
    }
    lines
}

/// The credential an `AUTH` exchange presented.
#[derive(Debug)]
struct PresentedCredential {
    user: String,
    password: String,
}

/// The `SASL` mechanisms this conversation serves, both of which carry a user name and a
/// password: `PLAIN` (RFC 4616) and `LOGIN`, the one every SMTP client still offers.
const AUTH_PLAIN: &str = "PLAIN";
/// See [`AUTH_PLAIN`].
const AUTH_LOGIN: &str = "LOGIN";

/// Run the `AUTH` exchange `parameters` opened and answer the credential it presented, or `None`
/// for a mechanism this conversation does not serve or an exchange the sender did not complete.
async fn authenticated(
    wire: &mut Wire,
    parameters: &str,
) -> std::io::Result<Option<PresentedCredential>> {
    let (mechanism, initial) = split_command(parameters);
    let mechanism = mechanism.to_ascii_uppercase();
    match mechanism.as_str() {
        AUTH_PLAIN => {
            // "The client may include an initial response" (RFC 4954 section 4); without one the
            // server asks for it with an empty challenge.
            let response = match initial.is_empty() {
                false => initial.to_string(),
                true => match challenged(wire, "").await? {
                    Some(response) => response,
                    None => return Ok(None),
                },
            };
            let Some(decoded) = decoded_base64(&response) else {
                return Ok(None);
            };
            // `authzid NUL authcid NUL passwd` (RFC 4616 section 2).
            let mut fields = decoded.split('\0');
            let _authorisation_identity = fields.next();
            let (Some(user), Some(password)) = (fields.next(), fields.next()) else {
                return Ok(None);
            };
            Ok(Some(PresentedCredential {
                user: user.to_string(),
                password: password.to_string(),
            }))
        }
        AUTH_LOGIN => {
            // The two base64 challenges `LOGIN` is defined by: the prompts a client answers with
            // the user name and then the password.
            let Some(user) = challenged(wire, &::aws_smithy_types::base64::encode("Username:"))
                .await?
                .and_then(|answer| decoded_base64(&answer))
            else {
                return Ok(None);
            };
            let Some(password) = challenged(wire, &::aws_smithy_types::base64::encode("Password:"))
                .await?
                .and_then(|answer| decoded_base64(&answer))
            else {
                return Ok(None);
            };
            Ok(Some(PresentedCredential { user, password }))
        }
        _ => Ok(None),
    }
}

/// Send one `334` challenge and read the line the sender answers it with, or `None` for a sender
/// that cancelled the exchange (`*`), sent a line this conversation will not read, or went away.
async fn challenged(wire: &mut Wire, challenge: &str) -> std::io::Result<Option<String>> {
    wire.reply(334, challenge).await?;
    match wire.read_line().await? {
        Line::Text(line) if line.trim() == AUTH_CANCELLED => Ok(None),
        Line::Text(line) => Ok(Some(line.trim().to_string())),
        Line::TooLong | Line::Closed => Ok(None),
    }
}

/// What a sender sends to cancel an `AUTH` exchange (RFC 4954 section 4).
const AUTH_CANCELLED: &str = "*";

/// The text `response` carries, or `None` for a response that is not base64 or does not decode
/// to text — in either case no credential was presented.
///
/// The codec is the workspace's own (`aws_smithy_types::base64`, which every emulated service
/// decodes base64 with), so nothing here implements the encoding.
fn decoded_base64(response: &str) -> Option<String> {
    let decoded = ::aws_smithy_types::base64::decode(response.trim()).ok()?;
    String::from_utf8(decoded).ok()
}

/// The verb of a command line and whatever follows it, with no allocation: SMTP separates the
/// two with a space, and a verb on its own has empty parameters.
fn split_command(line: &str) -> (&str, &str) {
    let line = line.trim_end_matches(['\r', '\n']);
    match line.split_once(' ') {
        Some((verb, rest)) => (verb, rest.trim_start()),
        None => (line, ""),
    }
}

/// The address of a `MAIL FROM:<…>` or `RCPT TO:<…>` parameter list, or `None` for parameters
/// that name no address.
///
/// RFC 5321 section 4.1.2 writes the address in angle brackets and allows `ESMTP` parameters
/// after it, so the value is read up to the closing bracket and whatever follows is a parameter
/// rather than part of the address. The empty path `<>` — the null reverse-path a bounce is sent
/// from — reads as the empty address, which is an address the envelope may carry.
fn address_parameter(parameters: &str, keyword: &str) -> Option<String> {
    let (named, rest) = parameters.split_once(':')?;
    if !named.trim().eq_ignore_ascii_case(keyword) {
        return None;
    }
    let rest = rest.trim_start();
    let Some(inside) = rest.strip_prefix('<') else {
        // A sender that wrote the address without brackets: take the first token, which is the
        // path, and leave any parameters after it.
        let path = rest.split_whitespace().next().unwrap_or_default();
        return (!path.is_empty()).then(|| path.to_string());
    };
    let (path, _parameters) = inside.split_once('>')?;
    Some(path.to_string())
}

/// One line read off the connection.
enum Line {
    /// A complete line, without its terminator.
    Text(String),
    /// A line longer than [`MAX_LINE_BYTES`], which this conversation will not read.
    TooLong,
    /// The sender closed the connection.
    Closed,
}

/// One line read off the connection as bytes; see [`Wire::read_raw_line`].
enum RawLine {
    Bytes(Vec<u8>),
    TooLong,
    Closed,
}

/// One document read off the connection.
enum Document {
    /// The document, with its dot-stuffing undone and its terminator removed.
    Complete(Vec<u8>),
    /// A document past [`MAX_MESSAGE_BYTES`].
    TooLarge,
    /// The sender closed the connection before ending the document.
    Closed,
}

/// The connection, with the bytes read off it but not yet consumed.
///
/// Reads are done here rather than through a buffered reader so that `STARTTLS` can replace the
/// connection: what the core hands back after the handshake is a different stream, and the bytes
/// read before it are DISCARDED, as RFC 3207 section 4.2 requires.
struct Wire {
    conn: ListenerConn,
    buffered: Vec<u8>,
}

impl Wire {
    fn new(conn: ListenerConn) -> Self {
        Self {
            conn,
            buffered: Vec::new(),
        }
    }

    /// Write one reply: `<code> <text>`.
    async fn reply(&mut self, code: u16, text: &str) -> std::io::Result<()> {
        self.write_all(format!("{code} {text}\r\n").as_bytes()).await
    }

    /// Write a multi-line reply, which marks every line but the last with `-` (RFC 5321 section
    /// 4.2.1).
    async fn reply_lines(&mut self, code: u16, lines: &[String]) -> std::io::Result<()> {
        let mut written = String::new();
        for (index, line) in lines.iter().enumerate() {
            let last = index + 1 == lines.len();
            let separator = if last { ' ' } else { '-' };
            written.push_str(&format!("{code}{separator}{line}\r\n"));
        }
        self.write_all(written.as_bytes()).await
    }

    async fn write_all(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        self.conn.write_all(bytes).await?;
        self.conn.flush().await
    }

    /// Read one command line, bounded by [`MAX_LINE_BYTES`].
    ///
    /// The text is read with a LOSSY decoding, so a command carrying bytes that are not UTF-8 is
    /// answered as the unrecognised command it is rather than ending the session.
    async fn read_line(&mut self) -> std::io::Result<Line> {
        Ok(match self.read_raw_line().await? {
            RawLine::Bytes(bytes) => Line::Text(
                String::from_utf8_lossy(&bytes)
                    .trim_end_matches(['\r', '\n'])
                    .to_string(),
            ),
            RawLine::TooLong => Line::TooLong,
            RawLine::Closed => Line::Closed,
        })
    }

    /// Read one line as BYTES, which is how the document a `DATA` command opens is read: a
    /// message body is not required to be text, so nothing is decoded on the way in.
    async fn read_raw_line(&mut self) -> std::io::Result<RawLine> {
        loop {
            if let Some(end) = self.buffered.iter().position(|byte| *byte == b'\n') {
                let mut line: Vec<u8> = self.buffered.drain(..=end).collect();
                while matches!(line.last(), Some(b'\r' | b'\n')) {
                    line.pop();
                }
                return Ok(RawLine::Bytes(line));
            }
            if self.buffered.len() > MAX_LINE_BYTES {
                return Ok(RawLine::TooLong);
            }
            if !self.fill().await? {
                return Ok(RawLine::Closed);
            }
        }
    }

    /// Read the document a `DATA` command opened: every line until the one holding a single dot,
    /// with the dot-stuffing RFC 5321 section 4.5.2 requires undone, bounded by
    /// [`MAX_MESSAGE_BYTES`].
    async fn read_message(&mut self) -> std::io::Result<Document> {
        let mut document: Vec<u8> = Vec::new();
        loop {
            match self.read_raw_line().await? {
                RawLine::Bytes(line) => {
                    if line == b"." {
                        return Ok(Document::Complete(document));
                    }
                    // "If the first character is a period … the receiver … deletes it"
                    // (RFC 5321 section 4.5.2).
                    let line = match line.split_first() {
                        Some((b'.', rest)) => rest,
                        _ => line.as_slice(),
                    };
                    if document.len().saturating_add(line.len()) > MAX_MESSAGE_BYTES {
                        return Ok(Document::TooLarge);
                    }
                    document.extend_from_slice(line);
                    document.extend_from_slice(b"\r\n");
                }
                // A line longer than one line may be is refused as an over-large document: the
                // sender is writing bytes this conversation will not buffer either way.
                RawLine::TooLong => return Ok(Document::TooLarge),
                RawLine::Closed => return Ok(Document::Closed),
            }
        }
    }

    /// Read more bytes; `false` when the sender closed the connection.
    async fn fill(&mut self) -> std::io::Result<bool> {
        let mut chunk = [0u8; READ_CHUNK_BYTES];
        let read = self.conn.read(&mut chunk).await?;
        if read == 0 {
            return Ok(false);
        }
        self.buffered
            .extend_from_slice(chunk.get(..read).unwrap_or_default());
        Ok(true)
    }

    /// Run the server side of the TLS handshake the sender asked for, and read the session on the
    /// decrypted stream; `None` for a handshake that did not complete, which ends the session.
    async fn upgraded(self, upgrader: &TlsUpgrader) -> Option<Wire> {
        // ALPN is not negotiated for SMTP: the protocol above the handshake is the one the
        // conversation was already speaking.
        match upgrader.accept(self.conn, None).await {
            Ok((conn, _alpn)) => Some(Wire::new(conn)),
            Err(error) => {
                ::tracing::debug!(%error, "a STARTTLS handshake on an ingress endpoint failed");
                None
            }
        }
    }
}

/// How many bytes are taken off the connection at a time.
const READ_CHUNK_BYTES: usize = 4 * 1024;

/// What the conversation answers a sender when the endpoint it dialled is not receiving mail —
/// the `421` RFC 5321 section 4.2.1 gives a service that is unavailable and is closing the
/// channel.
const SERVICE_NOT_AVAILABLE: &str = "4.3.2 Service not available, closing transmission channel";

/// What it answers a sender that said more than one session says.
const TOO_MANY_COMMANDS: &str = "4.3.2 Too many commands on this session, closing transmission \
                                 channel";

/// What it answers a line longer than [`MAX_LINE_BYTES`].
const LINE_TOO_LONG: &str = "5.5.2 Line too long";

/// What it answers a `STARTTLS` on a session that is already encrypted.
const ALREADY_ENCRYPTED: &str = "5.5.1 TLS is already active";

/// What it answers a `STARTTLS` this emulator has no TLS to serve.
const TLS_UNAVAILABLE: &str = "4.7.0 TLS not available at this time";

/// What it answers a `STARTTLS` it is about to run the handshake for.
const READY_FOR_TLS: &str = "2.0.0 Ready to start TLS";

/// What it answers a sender that must encrypt the session first.
const MUST_ISSUE_STARTTLS: &str = "5.7.0 Must issue a STARTTLS command first";

/// What it answers a second `AUTH` on an authenticated session.
const ALREADY_AUTHENTICATED: &str = "5.5.1 Already authenticated";

/// What it answers an `AUTH` naming a mechanism this conversation does not serve.
const AUTHENTICATION_MECHANISM: &str = "5.5.4 Unrecognized authentication type";

/// What it answers an accepted `AUTH`.
const AUTHENTICATION_SUCCEEDED: &str = "2.7.0 Authentication successful";

/// What it answers an `AUTH` whose credential the endpoint does not admit.
const AUTHENTICATION_FAILED: &str = "5.7.8 Authentication credentials invalid";

/// What it answers an envelope from a sender that has not authenticated on an endpoint that
/// authenticates senders.
const AUTHENTICATION_REQUIRED: &str = "5.7.0 Authentication required";

/// What it answers parameters it cannot read an address out of.
const SYNTAX_ERROR_IN_PARAMETERS: &str = "5.5.4 Syntax error in parameters or arguments";

/// What it answers an accepted `MAIL FROM`.
const SENDER_OK: &str = "2.1.0 Sender ok";

/// What it answers an accepted `RCPT TO`.
const RECIPIENT_OK: &str = "2.1.5 Recipient ok";

/// What it answers a `RCPT TO` or `DATA` before any `MAIL FROM`.
const NEED_MAIL_FIRST: &str = "5.5.1 Need MAIL command";

/// What it answers a `DATA` before any accepted `RCPT TO`.
const NEED_RECIPIENT_FIRST: &str = "5.5.1 Need RCPT command";

/// What it answers a `RCPT TO` past [`MAX_RECIPIENTS`].
const TOO_MANY_RECIPIENTS: &str = "4.5.3 Too many recipients";

/// What it answers a `DATA`, asking for the document (RFC 5321 section 4.1.1.4).
const START_MAIL_INPUT: &str = "Start mail input; end with <CRLF>.<CRLF>";

/// What it answers a document the endpoint accepted and ran its rule set over.
const MESSAGE_ACCEPTED: &str = "2.6.0 Message accepted for delivery";

/// What it answers a document past [`MAX_MESSAGE_BYTES`].
const MESSAGE_TOO_LARGE: &str = "5.3.4 Message size exceeds fixed maximum message size";

/// What it answers a document past the traffic policy's own `MaxMessageSizeBytes`.
const MESSAGE_OVER_POLICY_LIMIT: &str = "5.3.4 Message size exceeds the maximum allowed by the \
                                         traffic policy";

/// What it answers `RSET` and `NOOP`.
const RESET_OK: &str = "2.0.0 Reset ok";
/// See [`RESET_OK`].
const NOOP_OK: &str = "2.0.0 Ok";

/// What it answers `VRFY`, which this conversation does not answer about a mailbox — the `252`
/// RFC 5321 section 3.5.3 gives a server that "cannot verify the address" but will take the
/// message.
const CANNOT_VERIFY: &str = "2.5.2 Cannot VRFY user, but will accept message and attempt delivery";

/// What it answers `QUIT`.
const CLOSING_CHANNEL: &str = "2.0.0 Bye";

/// What it answers a verb it does not serve.
const COMMAND_UNRECOGNISED: &str = "5.5.2 Syntax error, command unrecognized";
