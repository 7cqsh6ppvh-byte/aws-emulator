// SPDX-License-Identifier: CC0-1.0

//! What one message delivered to an ingress endpoint carries, and what an archived copy of it
//! reports.
//!
//! A delivery is two things: the SMTP ENVELOPE the sender stated on the wire (its `HELO` name,
//! its `MAIL FROM` and every `RCPT TO` it was admitted for) and the RFC 5322 DOCUMENT it then
//! sent. The envelope is this module's own [`DeliveredMessage`]; the document is read with the
//! workspace's one reader of an RFC 5322 / MIME message (`mailparse`, which the SES surfaces
//! read `SendRawEmail`'s `RawMessage` with), so nothing here parses a header or a MIME tree by
//! hand.
//!
//! Both halves are what the model asks a reader of the archive for: `Row$Envelope` is "the SMTP
//! envelope information of the email" with the `Helo`, `From` and `To` the sender stated, while
//! `Row$To`, `Row$From`, `Row$Cc`, `Row$Subject`, `Row$MessageId`, `Row$Date`,
//! `Row$ReceivedHeaders`, `Row$InReplyTo`, `Row$XMailer`, `Row$XOriginalMailer` and
//! `Row$XPriority` are header fields of the document, and `Row$HasAttachments` is "a flag
//! indicating if the email has attachments". The reading happens ONCE, when the message is
//! archived, and what it produces is owned: a stored record borrows nothing from the bytes the
//! sender sent.
//!
//! BOUNDED, because a sender chooses the document: the bytes read are capped by the wire that
//! accepted them (`super::ingress_smtp::MAX_MESSAGE_BYTES`), a document declaring more MIME
//! containers than [`MAX_MULTIPART_CONTAINERS`] is never handed to the parser at all — the
//! descent that builds a MIME tree is one level deep per container, so the depth is the sender's
//! to choose and the count is read on the bytes first
//! ([`::service_common::mime_parse_bounds`]) — the MIME tree walk visits at most
//! [`MAX_READ_PARTS`] parts and decodes at most [`MAX_DECODED_BYTES`] across all of them, and
//! what one archived message RETAINS of the body is capped at [`MAX_ARCHIVED_BODY_BYTES`] per
//! kind.

use crate::ops::types::{Envelope, MessageBody, Row};

/// The most MIME parts the walk that reads a delivered message visits.
///
/// A sender chooses how many parts a message carries, so the walk is bounded rather than
/// following the tree it was handed: a message with more parts than this is read on the parts
/// the walk did visit. CHOSEN, like the other guards of this plane — far more than ordinary
/// mail carries, small enough that one delivery cannot make this process walk a tree of a
/// sender's choosing.
pub const MAX_READ_PARTS: usize = 64;

/// The most bytes the same walk DECODES across every part it visits: a transfer encoding can
/// expand, so the bound is on what comes out rather than on what arrived.
pub const MAX_DECODED_BYTES: usize = 1024 * 1024;

/// The most bytes of ONE kind of body (text, HTML) an archived message retains.
///
/// `GetArchiveMessageContent` "returns the textual content of a specific email message stored
/// in the archive" and the bytes live in this process's heap for as long as the archived
/// message does, so what is kept per message is capped: a longer body is retained up to this
/// bound. CHOSEN on the same reasoning as [`super::MAX_ARCHIVED_MESSAGES_PER_ARCHIVE`], which
/// bounds how many of them one archive holds.
pub const MAX_ARCHIVED_BODY_BYTES: usize = 64 * 1024;

/// The most MIME containers a delivered message may DECLARE before this reader parses it.
///
/// Parsing a MIME tree descends once per nesting level and the nesting is the sender's to
/// choose, so the SIZE bound on a message
/// ([`super::ingress_smtp::MAX_MESSAGE_BYTES`]) does not bound its DEPTH: one level costs a few
/// tens of bytes, and a stack exhausted by a deep descent ends the process rather than the
/// delivery. The containers a message declares are therefore counted on its BYTES first
/// ([`::service_common::mime_parse_bounds`], the workspace's one pre-parse reading of that
/// bound), and a message past this ceiling is read as a MALFORMED document — the same answer
/// this reader gives a document it cannot parse at all — rather than being handed to the
/// parser. CHOSEN, like the other guards of this plane: far deeper than ordinary mail nests,
/// shallow enough that the descent cannot reach the end of a thread's stack.
pub const MAX_MULTIPART_CONTAINERS: usize = 32;

/// What one delivery over an ingress endpoint's SMTP socket carried: the envelope the sender
/// stated, the document it sent, and the two facts about the connection a rule may evaluate.
#[derive(Debug, Clone)]
pub struct DeliveredMessage {
    /// The ingress endpoint the sender delivered to — `Row$IngressPointId`, "the ID of the
    /// ingress endpoint through which the email was received".
    pub ingress_point_id: String,
    /// The name the sender gave in `EHLO`/`HELO`, which `Envelope$Helo` reports.
    pub helo: Option<String>,
    /// The address the sender gave in `MAIL FROM`, which `Envelope$From` reports.
    pub mail_from: String,
    /// Every recipient the endpoint's traffic policy ADMITTED, in the order the sender named
    /// them — `Envelope$To`, "all SMTP TO entries given by the host from which the email was
    /// received".
    pub recipients: Vec<String>,
    /// The document itself, as the sender sent it.
    pub raw: Vec<u8>,
    /// Whether the session was encrypted when the message was sent, which is what a rule's
    /// `TLS` boolean attribute evaluates.
    pub over_tls: bool,
    /// Whether the session was encrypted from its FIRST byte — the implicit-TLS submission a
    /// client opens with a handshake rather than with `STARTTLS` — which is what a rule's
    /// `TLS_WRAPPED` boolean attribute evaluates.
    pub tls_wrapped: bool,
    /// Whether the sender authenticated on this session, which decides nothing here and is
    /// held because a rule set may be asked about it in future.
    pub authenticated: bool,
}

/// The textual body an archived message retains, as `GetArchiveMessageContent` reports it.
#[derive(Debug, Clone, Default)]
pub struct ArchivedMessageContent {
    /// `MessageBody$Text`: "the plain text body content of the message", or `None` for a
    /// message that carried none.
    pub text: Option<String>,
    /// `MessageBody$Html`: "the HTML body content of the message", or `None` for a message
    /// that carried none.
    pub html: Option<String>,
    /// `MessageBody$MessageMalformed`: "a flag indicating if the email was malformed", which
    /// is what this reader answers for a document it could not read as a MIME message at all.
    pub malformed: bool,
}

impl ArchivedMessageContent {
    /// This content as the modelled `MessageBody` a content read reports.
    pub fn body(&self) -> MessageBody {
        MessageBody {
            text: self.text.clone(),
            html: self.html.clone(),
            message_malformed: Some(self.malformed),
        }
    }
}

/// One delivered document, read: its top-level header fields, the textual body it carries and
/// whether it carries an attachment.
///
/// Owned, so a stored record keeps nothing borrowed from the delivery, and read once per
/// delivery rather than per rule that asks about it.
#[derive(Debug, Clone, Default)]
pub struct ReadMessage {
    /// The top-level header fields, in the order the document states them, with each name
    /// folded to lower case — a field name "is case-insensitive" (RFC 5322 section 1.2.2), so
    /// folding it is what lets a lookup name the field in any spelling.
    headers: Vec<(String, String)>,
    /// The body the document carries, bounded as [`MAX_ARCHIVED_BODY_BYTES`] says.
    content: ArchivedMessageContent,
    /// Whether any part of the document is an attachment; see [`Self::has_attachments`].
    has_attachments: bool,
}

impl ReadMessage {
    /// Read `raw` as an RFC 5322 / MIME document.
    ///
    /// A document this reader cannot read at all is reported as MALFORMED rather than refused:
    /// the message was already ACCEPTED on the wire when this runs, and `MessageBody` models
    /// that flag for exactly this case. A document declaring more containers than
    /// [`MAX_MULTIPART_CONTAINERS`] is reported the same way and is never handed to the parser,
    /// because the descent that would build its tree is the sender's to choose.
    pub fn read(raw: &[u8]) -> Self {
        let within_depth =
            ::service_common::mime_parse_bounds::within_container_bound(raw, MAX_MULTIPART_CONTAINERS);
        if !within_depth {
            ::tracing::warn!(
                bytes = raw.len(),
                "a delivered message declares more MIME containers than this emulator parses: it \
                 is archived as a malformed document and its parts are not read"
            );
        }
        let parsed = within_depth
            .then(|| ::mailparse::parse_mail(raw).ok())
            .flatten();
        let Some(parsed) = parsed else {
            return Self {
                content: ArchivedMessageContent {
                    malformed: true,
                    ..ArchivedMessageContent::default()
                },
                ..Self::default()
            };
        };
        let headers = parsed
            .headers
            .iter()
            .map(|header| {
                (
                    ::mailparse::MailHeader::get_key(header).to_ascii_lowercase(),
                    ::mailparse::MailHeader::get_value(header),
                )
            })
            .collect();
        let mut read = Self {
            headers,
            content: ArchivedMessageContent::default(),
            has_attachments: false,
        };
        read.read_parts(&parsed);
        read
    }

    /// Walk the document's parts, taking the first body of each kind and noting whether any
    /// part is an attachment.
    ///
    /// Breadth-first over an explicit stack, so no sender-chosen nesting recurses, and bounded
    /// both in the parts it visits ([`MAX_READ_PARTS`]) and in the bytes it decodes across all
    /// of them ([`MAX_DECODED_BYTES`]).
    fn read_parts(&mut self, parsed: &::mailparse::ParsedMail<'_>) {
        let mut pending: std::collections::VecDeque<&::mailparse::ParsedMail<'_>> =
            std::collections::VecDeque::new();
        pending.push_back(parsed);
        let mut visited = 0usize;
        let mut decoded = 0usize;
        while let Some(part) = pending.pop_front() {
            visited = visited.saturating_add(1);
            if visited > MAX_READ_PARTS || decoded > MAX_DECODED_BYTES {
                return;
            }
            if is_attachment(part) {
                self.has_attachments = true;
            }
            let mime = part.ctype.mimetype.to_ascii_lowercase();
            let wanted = match mime.as_str() {
                TEXT_PLAIN => Some(false),
                TEXT_HTML => Some(true),
                _ => None,
            };
            if let Some(html) = wanted {
                let held = match html {
                    true => &self.content.html,
                    false => &self.content.text,
                };
                if held.is_none() && !is_attachment(part) {
                    if let Ok(body) = part.get_body() {
                        decoded = decoded.saturating_add(body.len());
                        let kept = Some(truncated(&body, MAX_ARCHIVED_BODY_BYTES));
                        match html {
                            true => self.content.html = kept,
                            false => self.content.text = kept,
                        }
                    }
                }
            }
            pending.extend(part.subparts.iter());
        }
    }

    /// The value of the header field `name`, in any spelling of that name, or `None` for a
    /// field the document does not carry. The FIRST occurrence, which is the one a reader of
    /// a repeated field takes.
    pub fn header(&self, name: &str) -> Option<&str> {
        let name = name.to_ascii_lowercase();
        self.headers
            .iter()
            .find(|(held, _)| *held == name)
            .map(|(_, value)| value.as_str())
    }

    /// Every value of the header field `name`, in the order the document states them — what
    /// `Row$ReceivedHeaders` ("the received headers from the email delivery path") reports for
    /// the `Received` field.
    pub fn header_values(&self, name: &str) -> Vec<String> {
        let name = name.to_ascii_lowercase();
        self.headers
            .iter()
            .filter(|(held, _)| *held == name)
            .map(|(_, value)| value.clone())
            .collect()
    }

    /// Whether the document carries an attachment, as `Row$HasAttachments` reports it.
    pub fn has_attachments(&self) -> bool {
        self.has_attachments
    }

    /// The body this document's archived copy retains.
    pub fn content(&self) -> ArchivedMessageContent {
        self.content.clone()
    }

    /// The modelled `Row` an archive search reports for this message, with the envelope the
    /// delivery stated and the ids of what received and accepted it.
    ///
    /// `ArchivedMessageId` and `ReceivedTimestamp` are NOT filled here: the stored record
    /// fills both from the values it is keyed and ordered by
    /// ([`super::ArchivedMessageRecord::row`]). `SenderIpAddress` is left absent because a native
    /// handler of this emulator is handed the connection and not the address it came from, so
    /// there is no client address to report.
    pub fn row(&self, delivery: &DeliveredMessage, source_arn: &str) -> Row {
        Row {
            date: self.header(DATE_HEADER).map(str::to_string),
            to: self.header(TO_HEADER).map(str::to_string),
            from: self.header(FROM_HEADER).map(str::to_string),
            cc: self.header(CC_HEADER).map(str::to_string),
            subject: self.header(SUBJECT_HEADER).map(str::to_string),
            message_id: self.header(MESSAGE_ID_HEADER).map(str::to_string),
            has_attachments: Some(self.has_attachments),
            received_headers: Some(self.header_values(RECEIVED_HEADER)),
            in_reply_to: self.header(IN_REPLY_TO_HEADER).map(str::to_string),
            x_mailer: self.header(X_MAILER_HEADER).map(str::to_string),
            x_original_mailer: self.header(X_ORIGINAL_MAILER_HEADER).map(str::to_string),
            x_priority: self.header(X_PRIORITY_HEADER).map(str::to_string),
            ingress_point_id: Some(delivery.ingress_point_id.clone()),
            sender_hostname: delivery.helo.clone(),
            envelope: Some(Envelope {
                helo: delivery.helo.clone(),
                from: Some(delivery.mail_from.clone()),
                to: Some(delivery.recipients.clone()),
            }),
            source_arn: Some(source_arn.to_string()),
            ..Row::default()
        }
    }
}

/// Whether one MIME part is an attachment rather than a body: "attachment" is the
/// `Content-Disposition` RFC 2183 defines for a part "separate from the main body", and a part
/// that names a FILENAME is one a mail client saves whatever its disposition says.
fn is_attachment(part: &::mailparse::ParsedMail<'_>) -> bool {
    let disposition = part.get_content_disposition();
    matches!(
        disposition.disposition,
        ::mailparse::DispositionType::Attachment
    ) || disposition.params.contains_key(FILENAME_PARAMETER)
}

/// `text` with at most `limit` bytes kept, cut at a character boundary so what is retained is
/// still text.
fn truncated(text: &str, limit: usize) -> String {
    if text.len() <= limit {
        return text.to_string();
    }
    let mut end = limit;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    text.get(..end).unwrap_or_default().to_string()
}

/// The MIME type of a plain-text body part, which `MessageBody$Text` reports.
const TEXT_PLAIN: &str = "text/plain";

/// The MIME type of an HTML body part, which `MessageBody$Html` reports.
const TEXT_HTML: &str = "text/html";

/// The `Content-Disposition` parameter that names the file a part is saved as; see
/// [`is_attachment`].
const FILENAME_PARAMETER: &str = "filename";

/// The RFC 5322 header fields the modelled `Row` reports, each named as that field is spelled.
const DATE_HEADER: &str = "Date";
/// See [`DATE_HEADER`].
const TO_HEADER: &str = "To";
/// See [`DATE_HEADER`].
const FROM_HEADER: &str = "From";
/// See [`DATE_HEADER`].
const CC_HEADER: &str = "Cc";
/// See [`DATE_HEADER`].
const SUBJECT_HEADER: &str = "Subject";
/// See [`DATE_HEADER`].
const MESSAGE_ID_HEADER: &str = "Message-ID";
/// See [`DATE_HEADER`].
const RECEIVED_HEADER: &str = "Received";
/// See [`DATE_HEADER`].
const IN_REPLY_TO_HEADER: &str = "In-Reply-To";
/// See [`DATE_HEADER`].
const X_MAILER_HEADER: &str = "X-Mailer";
/// See [`DATE_HEADER`].
const X_ORIGINAL_MAILER_HEADER: &str = "X-Original-Mailer";
/// See [`DATE_HEADER`].
const X_PRIORITY_HEADER: &str = "X-Priority";
