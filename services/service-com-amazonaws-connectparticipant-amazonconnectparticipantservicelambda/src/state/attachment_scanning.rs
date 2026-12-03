// SPDX-License-Identifier: CC0-1.0

//! The SCAN one chat file is held to before it is shared, and what the scanner's answer
//! settles that file's `ArtifactStatus` to.
//!
//! A chat scans its files only where that scanning was CONFIGURED, which is the Amazon
//! Connect service (an integration association of the file-scanner type, pointing at a
//! Lambda function): no call this service's API carries configures it, exactly as none
//! creates the chat session itself. So the scanner lives on the session that service
//! registers here ([`ChatSession::file_scanner`]), and this module is what the operation
//! that CONFIRMS an upload does with it — the file is handed to the scanner, and the
//! verdict that INVOCATION came to is the status the attachment carries from then on
//! ([`scanned_status`]), which `GetTranscript` reports in `AttachmentItem$Status`.
//!
//! The scanner is an AWS Lambda function, so it is INVOKED, over the emulator's own
//! in-process transport ([`::smithy_server_runtime::OperationContext::callback`]) and
//! nowhere else: no socket is opened, no name is resolved, and nothing outside this process
//! is reachable from it. The endpoint URL below is addressing for that transport, built
//! from the Region alone — and that Region is a Region LABEL by the time it gets here (the
//! component that publishes the scanner reads it), so no text of a request can steer the
//! address.
//!
//! `ArtifactStatus` is a CLOSED set of three — [`ARTIFACT_STATUS_APPROVED`],
//! [`ARTIFACT_STATUS_REJECTED`] and [`ARTIFACT_STATUS_IN_PROGRESS`], the last of which is
//! the status of a scan that has not returned — so it carries no way to say "the scan could
//! not be completed": a file a configured scan did not APPROVE is not a file this chat
//! shares, and it settles to [`ARTIFACT_STATUS_REJECTED`]. A chat with no scanner
//! configured is held to no scan at all, and its confirmed upload is approved as it always
//! was.

use super::{ChatSession, ARTIFACT_STATUS_APPROVED, ARTIFACT_STATUS_REJECTED};

/// The member of the scanner's own answer that carries its verdict on the file it was
/// handed. The answer is the function's document rather than a modelled shape, so the name
/// is the scanner contract's, and it is read regardless of case: a document is the
/// customer's own, and the two spellings name one member.
const SCANNER_VERDICT_MEMBER: &str = "Status";

/// The `FileUseCaseType` a chat attachment is scanned under, from the Amazon Connect enum
/// the file document belongs to
/// (`smithy_query(query="shape",shape="FileUseCaseType")`, on that service's model).
const FILE_USE_CASE_ATTACHMENT: &str = "ATTACHMENT";

/// The scanner one chat's files are handed to, as the component that configured that
/// scanning published it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileScanner {
    /// The ARN of the Lambda function each file is handed to.
    pub scanner_arn: String,
    /// The Region the scanner is invoked in.
    pub region: String,
}

/// What came of handing ONE file to a scanner.
///
/// Every variant is about that single invocation, so what one file of a chat came to says
/// nothing about the next one's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scan {
    /// The scanner RAN and returned the verdict that allows the file.
    Approved,
    /// The scan did not clear the file: the scanner returned the verdict that turns it away,
    /// returned an answer stating no verdict at all, raised, or could not be invoked.
    Rejected,
}

/// The `ArtifactStatus` a file whose own scan came to `scan` carries.
///
/// The ONE place the scan is turned into the status, so the operation that settles an
/// attachment and any later reader of it agree on it.
#[must_use]
pub fn scanned_status(scan: Scan) -> &'static str {
    match scan {
        Scan::Approved => ARTIFACT_STATUS_APPROVED,
        Scan::Rejected => ARTIFACT_STATUS_REJECTED,
    }
}

/// What a scanner that RETURNED said about the file it was handed.
///
/// The answer is the scanner's own document, so it is read for the verdict it states and for
/// nothing else: only the verdict that allows the file clears it, and an answer stating no
/// verdict this service can read — a document it cannot parse included — is a scan that
/// allowed nothing.
fn verdict_of(answer: Option<&::aws_sdk_lambda::primitives::Blob>) -> Scan {
    let approved = answer
        .and_then(|blob| ::serde_json::from_slice::<::serde_json::Value>(blob.as_ref()).ok())
        .and_then(|document| {
            document
                .as_object()?
                .iter()
                .find(|(member, _)| member.eq_ignore_ascii_case(SCANNER_VERDICT_MEMBER))
                .and_then(|(_, value)| value.as_str())
                .map(str::to_string)
        })
        .is_some_and(|verdict| verdict.eq_ignore_ascii_case(ARTIFACT_STATUS_APPROVED));
    if approved {
        Scan::Approved
    } else {
        Scan::Rejected
    }
}

/// The file a scanner is handed: the chat it belongs to and the file's own metadata, as this
/// service's attachment record holds it.
#[derive(Debug, Clone)]
pub struct ScannedFile {
    /// `Item$ContactId`: the contact this file was uploaded on.
    pub contact_id: String,
    /// `GetTranscriptResponse$InitialContactId`: the first contact of the chat session.
    pub initial_contact_id: String,
    /// The attachment's own identifier (`ArtifactId`).
    pub attachment_id: String,
    /// `AttachmentName`, the case-sensitive name the upload was declared with.
    pub name: String,
    /// `AttachmentSizeInBytes`, the size the upload declared.
    pub size_in_bytes: i64,
    /// `ContentType`, the MIME file type the upload declared.
    pub content_type: String,
}

impl ScannedFile {
    /// The event document the scanner is invoked with: this file, under the member names the
    /// scanner contract publishes them under.
    ///
    /// Those names are the contract's own, NOT the names this service's `AttachmentItem`
    /// carries: the scanner is a function the CUSTOMER wrote against the attachment-scanning
    /// contract, so the file reaches it as the `File` document Amazon Connect describes an
    /// attached file with (`smithy_query(query="shape",shape="AttachedFile")`, on that
    /// service's model: `FileId`, `FileName`, `FileSizeInBytes`, `FileUseCaseType`) beside
    /// the chat's own identifiers, each spelled as that contract spells it. A document naming
    /// them otherwise is one a scanner written for AWS cannot read, and an invocation that
    /// raises on it clears nothing.
    #[must_use]
    pub fn event(&self) -> String {
        ::serde_json::json!({
            "ContactId": self.contact_id,
            "InitialContactId": self.initial_contact_id,
            "File": {
                "FileId": self.attachment_id,
                "FileName": self.name,
                "FileSizeInBytes": self.size_in_bytes,
                "FileUseCaseType": FILE_USE_CASE_ATTACHMENT,
                "ContentType": self.content_type,
            },
        })
        .to_string()
    }
}

impl ChatSession {
    /// The file `attachment` of this chat, as the scanner is handed it.
    #[must_use]
    pub fn scanned_file(&self, attachment: &super::Attachment) -> ScannedFile {
        ScannedFile {
            contact_id: self.contact_id.clone(),
            initial_contact_id: self.initial_contact_id.clone(),
            attachment_id: attachment.id.clone(),
            name: attachment.name.clone(),
            size_in_bytes: attachment.size_in_bytes,
            content_type: attachment.content_type.clone(),
        }
    }
}

/// Hand `file` to `scanner` and report what came of THAT invocation.
///
/// Synchronous (`RequestResponse`), because the verdict is what the file's status settles to:
/// "Keep the connection open until the function returns a response or times out", so the
/// answer is known before the confirmation is answered — and the attachment stays
/// [`super::ARTIFACT_STATUS_IN_PROGRESS`] for as long as the scan has not returned, which is
/// what every read of it reports meanwhile.
///
/// "An unhandled error is still HTTP 200" — a run that raised is answered with the
/// `FunctionError` signal rather than a fault — so an invocation carrying that signal cleared
/// nothing. A fault Lambda STATES (no such function, an invocation it refuses) and a
/// transport that carried no answer at all are the same for this file: no scan approved it,
/// and the closed `ArtifactStatus` set has no third terminal value to say so with.
///
/// A run that RETURNED is read for the verdict it answered with ([`verdict_of`]): the outcome
/// belongs to this one invocation, so two files of one chat handed to one scanner can come to
/// two different things.
pub async fn scan_file(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    scanner: &FileScanner,
    file: &ScannedFile,
) -> Scan {
    let answered = lambda_client(ctx, &scanner.region)
        .invoke()
        .function_name(&scanner.scanner_arn)
        .invocation_type(::aws_sdk_lambda::types::InvocationType::RequestResponse)
        .payload(::aws_sdk_lambda::primitives::Blob::new(
            file.event().into_bytes(),
        ))
        .send()
        .await;
    match answered {
        Ok(answer) => {
            if answer
                .function_error()
                .is_some_and(|signal| !signal.is_empty())
            {
                Scan::Rejected
            } else {
                verdict_of(answer.payload())
            }
        }
        Err(failure) => {
            if failure.as_service_error().is_none() {
                ::tracing::warn!(
                    named = ?scanner.scanner_arn,
                    error = %::aws_smithy_types::error::display::DisplayErrorContext(&failure),
                    "the chat's file scanner could not be reached, so no scan cleared this file"
                );
            }
            Scan::Rejected
        }
    }
}

/// Lambda's client for `region`, over the in-process callback into this same emulator.
///
/// The transport is in-process, so this disables what a network client needs and this one
/// cannot have: retries, timeouts, stalled-stream protection and identity caching each need a
/// sleep implementation the callback transport is not given, and there is nothing to retry
/// behind it anyway. The credentials are the emulator's own, as every in-process hop's are;
/// the chat participant's own connection token is never forwarded.
fn lambda_client(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    region: &str,
) -> ::aws_sdk_lambda::Client {
    let config = ::aws_sdk_lambda::Config::builder()
        .behavior_version(::aws_sdk_lambda::config::BehaviorVersion::latest())
        .http_client(ctx.callback().http_client())
        .credentials_provider(ctx.callback().aws_credentials_provider())
        .region(::aws_sdk_lambda::config::Region::new(region.to_string()))
        .endpoint_url(format!("https://lambda.{region}.amazonaws.com"))
        .retry_config(::aws_sdk_lambda::config::retry::RetryConfig::disabled())
        .timeout_config(::aws_sdk_lambda::config::timeout::TimeoutConfig::disabled())
        .identity_cache(::aws_sdk_lambda::config::IdentityCache::no_cache())
        .stalled_stream_protection(
            ::aws_sdk_lambda::config::StalledStreamProtectionConfig::disabled(),
        )
        .build();
    ::aws_sdk_lambda::Client::from_conf(config)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A scanner's answer clears the file only where it states the approving verdict: the
    /// member is read whatever case it is spelled in, as is its value, and an answer stating
    /// no verdict this service can read clears nothing.
    #[test]
    fn only_an_approving_verdict_clears_the_file() {
        // (case, the scanner's answer, what the scan comes to)
        let rows: [(&str, Option<&str>, Scan); 12] = [
            ("the approving verdict", Some(r#"{"Status":"APPROVED"}"#), Scan::Approved),
            ("the rejecting verdict", Some(r#"{"Status":"REJECTED"}"#), Scan::Rejected),
            (
                "the member spelled in the other case",
                Some(r#"{"status":"APPROVED"}"#),
                Scan::Approved,
            ),
            (
                "the value spelled in lower case",
                Some(r#"{"Status":"approved"}"#),
                Scan::Approved,
            ),
            (
                "the approving verdict beside other members",
                Some(r#"{"Reason":"clean","Status":"APPROVED"}"#),
                Scan::Approved,
            ),
            (
                "a verdict outside the set",
                Some(r#"{"Status":"IN_PROGRESS"}"#),
                Scan::Rejected,
            ),
            ("no verdict member at all", Some(r#"{"Reason":"clean"}"#), Scan::Rejected),
            (
                "a verdict that is not a string",
                Some(r#"{"Status":true}"#),
                Scan::Rejected,
            ),
            ("an answer that is not an object", Some(r#""APPROVED""#), Scan::Rejected),
            ("a document that does not parse", Some("APPROVED"), Scan::Rejected),
            ("an empty answer", Some(""), Scan::Rejected),
            ("no answer at all", None, Scan::Rejected),
        ];
        for (case, answer, expected) in rows {
            let blob = answer.map(|body| ::aws_sdk_lambda::primitives::Blob::new(body.as_bytes()));
            let actual = verdict_of(blob.as_ref());
            assert_eq!(
                actual, expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }

    /// The status a file carries is the one its own scan came to, over both outcomes.
    #[test]
    fn the_status_is_the_scans_own_outcome() {
        for (scan, expected) in [
            (Scan::Approved, ARTIFACT_STATUS_APPROVED),
            (Scan::Rejected, ARTIFACT_STATUS_REJECTED),
        ] {
            let actual = scanned_status(scan);
            assert_eq!(
                actual, expected,
                "case {scan:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }

    /// The event document carries the file under the member names the scanner contract
    /// publishes, so a function written for AWS can read the file it is asked about.
    #[test]
    fn the_event_names_the_file_as_the_contract_does() {
        let file = ScannedFile {
            contact_id: "contact-1".to_string(),
            initial_contact_id: "contact-0".to_string(),
            attachment_id: "attachment-1".to_string(),
            name: "report.txt".to_string(),
            size_in_bytes: 11,
            content_type: "text/plain".to_string(),
        };
        let event: ::serde_json::Value =
            ::serde_json::from_str(&file.event()).expect("the event is a JSON document");
        for (member, expected) in [
            ("FileName", ::serde_json::json!("report.txt")),
            ("FileId", ::serde_json::json!("attachment-1")),
            ("FileSizeInBytes", ::serde_json::json!(11)),
            ("ContentType", ::serde_json::json!("text/plain")),
            ("FileUseCaseType", ::serde_json::json!(FILE_USE_CASE_ATTACHMENT)),
        ] {
            let actual = &event["File"][member];
            assert_eq!(
                *actual, expected,
                "case {member:?}: expected {expected:?}, got {actual:?}"
            );
        }
        assert_eq!(
            event["ContactId"],
            ::serde_json::json!("contact-1"),
            "the event names the contact the file was uploaded on, got {event}"
        );
        assert_eq!(
            event["InitialContactId"],
            ::serde_json::json!("contact-0"),
            "and the first contact of its chat session, got {event}"
        );
    }
}
