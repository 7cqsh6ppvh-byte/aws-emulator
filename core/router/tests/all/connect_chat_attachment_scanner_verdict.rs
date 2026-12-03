// SPDX-License-Identifier: CC0-1.0

//! The FILE SCANNING an Amazon Connect chat attachment is held to, across the services that
//! own its three halves: Amazon Connect configures the instance and associates the scanner,
//! AWS Lambda owns that scanner and runs it, and the Connect Participant Service owns the
//! calls that upload a chat file and read the conversation back.
//!
//! RULE: **the `ArtifactStatus` a chat attachment carries is the verdict the file scanner
//! integrated with its instance returned for THAT file — `APPROVED` for a file its answer
//! allows and `REJECTED` for one it turns away or does not allow (an answer stating no
//! verdict, a run that raised, a function Lambda does not hold) — and a chat of an instance
//! with no scanner integrated is held to no scan, so its confirmed upload is `APPROVED`.**
//! The verdict is the scanner's reply alone: it is not derivable from the file's name, size
//! or content type, and `GetTranscript` reports it in `AttachmentItem$Status` on every read.
//!
//! The rows span what the rule generalises over: one scanner's three outcomes within one
//! chat (allowed, turned away, raised), a scanner whose answer states no verdict at all, a
//! scanner whose function Lambda no longer holds, an integration of the scanner type whose
//! target is not a function at all, and an instance integrated with no scanner — plus the two
//! moments the integration can be made, before the chat starts and while it is already
//! running.
//!
//! Several crates have to agree for that to hold, so the suite drives the WHOLE assembled
//! emulator rather than any one of them, and nothing below reads an emulator internal: the
//! scanners are deployed the way a client deploys one (a CloudFormation stack, which is what
//! archives the inline source into a deployment package), the file is uploaded through the
//! pre-signed target the data plane publishes, and the verdict is read back through
//! `GetTranscript`, as a chat client reads it.

use bytes::Bytes;
use serde_json::json;
use smithy_server_runtime::MultiServiceRouter;

use crate::cloudformation_apigatewayv2_resources::{cloudformation, REGION};
use crate::cloudformation_firehose_stream_stabilisation::wait_for_stack_status;
use crate::cloudwatch_alarm_action_reaches_its_subscribed_queue::router as emulator;
use crate::connect_chat_message_processing::{
    connect, instance_with_a_flow, participant, start_chat, Answered,
};
use crate::query_wire::{elements, outputs_of};

/// The account id every emulated ARN carries (`engine::EMULATOR_ACCOUNT_ID`).
const ACCOUNT: &str = "000000000000";

/// The `StackStatus` a completed create reports, from the model's own enum.
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";

/// `IntegrationType$FILE_SCANNER`, from Amazon Connect's own enum
/// (`smithy_query(query="shape",shape="IntegrationType")`): the integration whose target scans
/// the files attached to the instance's contacts.
const FILE_SCANNER: &str = "FILE_SCANNER";

/// The two terminal members of `com.amazonaws.connectparticipant#ArtifactStatus`
/// (`smithy_query(query="shape",shape="ArtifactStatus")` -> `APPROVED`, `REJECTED`,
/// `IN_PROGRESS`).
const APPROVED: &str = "APPROVED";
/// See [`APPROVED`].
const REJECTED: &str = "REJECTED";

/// The MIME type every file below is declared with, and the extension its name carries: one
/// type and one extension for every row, so nothing a row comes to can be read off them.
const TEXT_PLAIN: &str = "text/plain";
/// See [`TEXT_PLAIN`].
const TXT: &str = "txt";

/// The bytes one megabyte holds, the unit an attached-file size limit is stated in.
const MEGABYTE: i64 = 1024 * 1024;

/// The name stem the scanner turns away: a file whose name starts with it is the invocation
/// that returns the rejecting verdict.
const BLOCKED: &str = "blocked";

/// The name stem the scanner cannot scan: a file whose name starts with it is the invocation
/// that raises, which Lambda answers under the `FunctionError` signal rather than as a fault of
/// its own.
const UNSCANNABLE: &str = "unscannable";

/// ONE scanner that answers three kinds of file differently: it raises on a file it cannot
/// scan, returns the rejecting verdict for a file it turns away, and returns the approving one
/// for everything else.
///
/// It reads the file out of the event document it is handed — the `File` document's own
/// `FileName` — so a document that did not carry the file under that name would make every
/// invocation of it raise, whichever kind of file it was handed. The stems below are the PYTHON
/// spellings of the two Rust constants above.
const SELECTIVE_SCANNER: &str = r#"def handler(event, context):
    name = event["File"]["FileName"]
    if name.startswith("unscannable"):
        raise RuntimeError("this scanner cannot scan " + name)
    if name.startswith("blocked"):
        return {"Status": "REJECTED", "FileId": event["File"]["FileId"]}
    return {"Status": "APPROVED", "FileId": event["File"]["FileId"], "OnContact": event["ContactId"]}
"#;

/// A scanner that RUNS and returns a document stating no verdict at all: nothing in its answer
/// allows the file.
const SILENT_SCANNER: &str = r#"def handler(event, context):
    return {"Scanned": event["File"]["FileName"]}
"#;

/// The stack the scanners are deployed from: one function per source, plus the execution role
/// they run as. `Code.ZipFile` in a template is the function's source, which CloudFormation
/// archives into the deployment package Lambda runs.
fn template() -> String {
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Resources": {
            "ScannerRole": {
                "Type": "AWS::IAM::Role",
                "Properties": {
                    "AssumeRolePolicyDocument": {
                        "Version": "2012-10-17",
                        "Statement": [{
                            "Effect": "Allow",
                            "Principal": {"Service": "lambda.amazonaws.com"},
                            "Action": "sts:AssumeRole",
                        }],
                    },
                },
            },
            "SelectiveScanner": {
                "Type": "AWS::Lambda::Function",
                "Properties": {
                    "Runtime": "python3.12",
                    "Handler": "index.handler",
                    "Role": {"Fn::GetAtt": ["ScannerRole", "Arn"]},
                    "Code": {"ZipFile": SELECTIVE_SCANNER},
                },
            },
            "SilentScanner": {
                "Type": "AWS::Lambda::Function",
                "Properties": {
                    "Runtime": "python3.12",
                    "Handler": "index.handler",
                    "Role": {"Fn::GetAtt": ["ScannerRole", "Arn"]},
                    "Code": {"ZipFile": SILENT_SCANNER},
                },
            },
        },
        "Outputs": {
            "Selective": {"Value": {"Fn::GetAtt": ["SelectiveScanner", "Arn"]}},
            "Silent": {"Value": {"Fn::GetAtt": ["SilentScanner", "Arn"]}},
        },
    })
    .to_string()
}

/// Deploy the scanners and answer `(the selective scanner's ARN, the silent one's)`.
///
/// A stack that reports `CREATE_COMPLETE` is one whose functions the owning service reports
/// ready, so no further wait is needed before one is invoked: the CONDITION this waits on is
/// the stack's own completion.
async fn deploy_scanners(router: &MultiServiceRouter, stack: &str) -> (String, String) {
    let body = template();
    let (status, answered) = cloudformation(
        router,
        "CreateStack",
        &[
            ("StackName", stack),
            ("TemplateBody", &body),
            // The template declares a role of its own, which is what this acknowledges.
            ("Capabilities.member.1", "CAPABILITY_IAM"),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "setup: CreateStack got {status} with {answered}"
    );
    let (reached, described) = wait_for_stack_status(router, stack, CREATE_COMPLETE).await;
    let (_, events) = cloudformation(router, "DescribeStackEvents", &[("StackName", stack)]).await;
    assert_eq!(
        reached, CREATE_COMPLETE,
        "setup: expected the scanner stack to reach {CREATE_COMPLETE}, got {reached} with \
         resource failures {:?} in {described}",
        elements(&events, "ResourceStatusReason")
    );
    let outputs = outputs_of(&described);
    let arn_of = |key: &str| {
        outputs
            .get(key)
            .cloned()
            .unwrap_or_else(|| panic!("setup: the stack publishes {key}, got {outputs:?}"))
    };
    (arn_of("Selective"), arn_of("Silent"))
}

/// Associate the storage an attached file is kept in and allow the one extension every file
/// below carries: together, what lets this instance's chats share files at all.
async fn allow_chat_files(router: &MultiServiceRouter, instance_id: &str) {
    let associated = connect(
        router,
        "PUT",
        &format!("/instance/{instance_id}/storage-config"),
        Some(json!({
            "ResourceType": "ATTACHMENTS",
            "StorageConfig": {
                "StorageType": "S3",
                "S3Config": {"BucketName": "chat-attachments", "BucketPrefix": "chat/"},
            },
        })),
    )
    .await;
    assert_eq!(
        associated.status, 200,
        "setup: AssociateInstanceStorageConfig got {} {}",
        associated.status, associated.body
    );
    let configured = connect(
        router,
        "POST",
        &format!("/attached-files-configurations/{instance_id}/CHAT"),
        Some(json!({
            "MaximumSizeLimitInBytes": MEGABYTE,
            "ExtensionConfiguration": {"AllowedExtensions": [{"Extension": TXT}]},
        })),
    )
    .await;
    assert_eq!(
        configured.status, 200,
        "setup: UpdateAttachedFilesConfiguration got {} {}",
        configured.status, configured.body
    );
}

/// `CreateIntegrationAssociation` of the file-scanner type, pointing at `scanner_arn`.
async fn integrate_scanner(
    router: &MultiServiceRouter,
    instance_id: &str,
    scanner_arn: &str,
) -> Answered {
    connect(
        router,
        "PUT",
        &format!("/instance/{instance_id}/integration-associations"),
        Some(json!({
            "IntegrationType": FILE_SCANNER,
            "IntegrationArn": scanner_arn,
        })),
    )
    .await
}

/// Upload one file of `name` through the target `StartAttachmentUpload` publishes, confirm it,
/// and answer its `AttachmentId` — the sequence a chat client follows for every file it shares.
async fn share_file(
    router: &MultiServiceRouter,
    connection_token: &str,
    name: &str,
    body: &str,
) -> String {
    let size = i64::try_from(body.len()).expect("a test file fits in the modelled size");
    let started = participant(
        router,
        "/participant/start-attachment-upload",
        connection_token,
        json!({
            "AttachmentName": name,
            "AttachmentSizeInBytes": size,
            "ContentType": TEXT_PLAIN,
            "ClientToken": format!("start-{name}"),
        }),
    )
    .await;
    assert_eq!(
        started.status, 200,
        "{name}: StartAttachmentUpload got {} {}",
        started.status, started.body
    );
    let attachment_id = started.body["AttachmentId"]
        .as_str()
        .unwrap_or_else(|| panic!("{name}: no AttachmentId in {}", started.body))
        .to_string();
    let url = started.body["UploadMetadata"]["Url"]
        .as_str()
        .unwrap_or_else(|| panic!("{name}: no UploadMetadata.Url in {}", started.body))
        .to_string();
    let headers: Vec<(String, String)> = started.body["UploadMetadata"]["HeadersToInclude"]
        .as_object()
        .unwrap_or_else(|| panic!("{name}: no HeadersToInclude in {}", started.body))
        .iter()
        .map(|(header, value)| {
            (
                header.clone(),
                value.as_str().unwrap_or_default().to_string(),
            )
        })
        .collect();

    // The pre-signed PUT, followed exactly as a client holding that URL would: the address as
    // signed, carrying no `Authorization` of its own, plus the headers reported with it.
    let mut request = http::Request::builder().method("PUT").uri(&url);
    for (header, value) in &headers {
        request = request.header(header, value);
    }
    let request = request
        .body(Bytes::from(body.as_bytes().to_vec()))
        .expect("a well-formed request to the published URL");
    let stored = router.dispatch(request).await.status().as_u16();
    assert_eq!(stored, 200, "{name}: the upload to the published target got HTTP {stored}");

    let confirmed = participant(
        router,
        "/participant/complete-attachment-upload",
        connection_token,
        json!({
            "AttachmentIds": [attachment_id.clone()],
            "ClientToken": format!("complete-{name}"),
        }),
    )
    .await;
    assert_eq!(
        confirmed.status, 200,
        "{name}: CompleteAttachmentUpload got {} {}",
        confirmed.status, confirmed.body
    );
    attachment_id
}

/// Every attachment the chat's transcript holds, as `(AttachmentName, Status)` sorted by name —
/// read back the way a chat client reads it.
async fn transcript_attachments(
    router: &MultiServiceRouter,
    connection_token: &str,
) -> Vec<(String, String)> {
    let read = participant(
        router,
        "/participant/transcript",
        connection_token,
        json!({"SortOrder": "ASCENDING", "MaxResults": 100}),
    )
    .await;
    assert_eq!(
        read.status, 200,
        "GetTranscript got {} {}",
        read.status, read.body
    );
    let mut held: Vec<(String, String)> = read.body["Transcript"]
        .as_array()
        .unwrap_or_else(|| panic!("GetTranscript answers a Transcript, got {}", read.body))
        .iter()
        .flat_map(|item| item["Attachments"].as_array().cloned().unwrap_or_default())
        .map(|attachment| {
            (
                attachment["AttachmentName"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
                attachment["Status"].as_str().unwrap_or_default().to_string(),
            )
        })
        .collect();
    held.sort();
    held
}

/// `GetAttachment` for one attachment of the chat.
async fn get_attachment(
    router: &MultiServiceRouter,
    connection_token: &str,
    attachment_id: &str,
) -> Answered {
    participant(
        router,
        "/participant/attachment",
        connection_token,
        json!({"AttachmentId": attachment_id}),
    )
    .await
}

/// The function name `function_arn` addresses: the last field of a function ARN
/// (`arn:aws:lambda:<region>:<account>:function:<name>`), which is what Lambda's own
/// `FunctionName` path label takes.
fn function_name_of(function_arn: &str) -> &str {
    function_arn
        .rsplit(':')
        .next()
        .unwrap_or_else(|| panic!("a function ARN carries its name, got {function_arn:?}"))
}

/// `DeleteFunction` on the function `name`, as a client tearing one down calls it, answering
/// the status Lambda reported.
async fn delete_function(router: &MultiServiceRouter, name: &str) -> u16 {
    let host = format!("lambda.{REGION}.amazonaws.com");
    let request = http::Request::builder()
        .method("DELETE")
        .uri(format!("https://{host}/2015-03-31/functions/{name}"))
        .header("host", &host)
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/lambda/\
                 aws4_request, SignedHeaders=host, Signature=abc"
            ),
        )
        .body(Bytes::new())
        .expect("a well-formed test request");
    router.dispatch(request).await.status().as_u16()
}

/// RULE: within one chat and ONE scanner, each file carries the verdict ITS OWN invocation came
/// to — so a scanner that allows one file, turns away another and raises on a third marks each
/// of them for what it did with that one, whatever the files' identical type and extension.
#[tokio::test]
async fn each_files_own_scanner_invocation_decides_its_status() {
    let router = emulator();
    let (selective, _) = deploy_scanners(&router, "chat-attachment-scanners").await;
    let (instance_id, flow_id) = instance_with_a_flow(&router, "attachment-scanning").await;
    allow_chat_files(&router, &instance_id).await;
    let integrated = integrate_scanner(&router, &instance_id, &selective).await;
    assert_eq!(
        integrated.status, 200,
        "setup: CreateIntegrationAssociation got {} {}",
        integrated.status, integrated.body
    );

    let (_, connection_token) = start_chat(&router, &instance_id, &flow_id).await;

    // (the file's name, the verdict this scanner's invocation for it comes to). Every file is
    // the same type and extension and carries the same bytes, so what each row comes to is the
    // scanner's answer and nothing else.
    let files: [(String, &str); 5] = [
        ("report.txt".to_string(), APPROVED),
        (format!("{BLOCKED}-payroll.txt"), REJECTED),
        ("notes.txt".to_string(), APPROVED),
        (format!("{UNSCANNABLE}-archive.txt"), REJECTED),
        (format!("{BLOCKED}-again.txt"), REJECTED),
    ];
    let mut expected: Vec<(String, String)> = Vec::new();
    let mut rejected_ids: Vec<String> = Vec::new();
    let mut approved_ids: Vec<String> = Vec::new();
    for (name, verdict) in &files {
        let attachment_id = share_file(&router, &connection_token, name, "the same bytes").await;
        if *verdict == APPROVED {
            approved_ids.push(attachment_id);
        } else {
            rejected_ids.push(attachment_id);
        }
        expected.push((name.clone(), (*verdict).to_string()));
    }
    expected.sort();

    let held = transcript_attachments(&router, &connection_token).await;
    assert_eq!(
        held, expected,
        "expected the transcript to hold {expected:?}, got {held:?}"
    );

    // The verdict is the gate a client reads before it offers the file: a file the scanner
    // turned away has no download, and one it allowed does.
    for attachment_id in &rejected_ids {
        let refused = get_attachment(&router, &connection_token, attachment_id).await;
        assert_eq!(
            refused.status, 400,
            "a file the scanner turned away is served no download, got {} {}",
            refused.status, refused.body
        );
    }
    for attachment_id in &approved_ids {
        let served = get_attachment(&router, &connection_token, attachment_id).await;
        assert_eq!(
            served.status, 200,
            "a file the scanner allowed is served its download, got {} {}",
            served.status, served.body
        );
    }

    // Reading the conversation again reports the same verdicts: each is what that file's own
    // scan came to, not a reading recomputed per call.
    for read in 1..=3 {
        let again = transcript_attachments(&router, &connection_token).await;
        assert_eq!(
            again, expected,
            "read {read} of 3: expected {expected:?}, got {again:?}"
        );
    }
}

/// RULE (the other answers a scan can come to, and the chat held to no scan): a scanner whose
/// answer states no verdict allows nothing, and neither does one whose function Lambda no
/// longer holds; an instance integrated with NO scanner — and one whose file-scanner
/// integration points at a resource that is not a function, so nothing scans — holds its chats
/// to no scan, and a confirmed upload of one is approved.
#[tokio::test]
async fn a_scan_that_allows_nothing_rejects_and_no_scanner_approves() {
    let router = emulator();
    let (selective, silent) = deploy_scanners(&router, "chat-attachment-scanners-answers").await;
    // An integration of the file-scanner type whose target is NOT a Lambda function: a scanner
    // is a function that is invoked for each file, so this integration scans nothing.
    let not_a_function = format!("arn:aws:voiceid:{REGION}:{ACCOUNT}:domain/EXAMPLE1234567890");

    // (case, the scanner this instance is integrated with, whether its function is torn down
    // after the integration is made, the verdict every file of its chat carries)
    let rows: [(&str, Option<&str>, bool, &str); 4] = [
        ("no scanner integrated at all", None, false, APPROVED),
        (
            "an integration whose target is not a function",
            Some(&not_a_function),
            false,
            APPROVED,
        ),
        (
            "a scanner whose answer states no verdict",
            Some(&silent),
            false,
            REJECTED,
        ),
        (
            "a scanner whose function Lambda no longer holds",
            Some(&selective),
            true,
            REJECTED,
        ),
    ];
    for (index, (case, scanner, torn_down, verdict)) in rows.iter().enumerate() {
        // One instance per row, so what each row's chat comes to is that row's own doing.
        let (instance_id, flow_id) =
            instance_with_a_flow(&router, &format!("attachment-scan-answer-{index}")).await;
        allow_chat_files(&router, &instance_id).await;
        if let Some(scanner) = scanner {
            let integrated = integrate_scanner(&router, &instance_id, scanner).await;
            assert_eq!(
                integrated.status, 200,
                "case {case:?}: CreateIntegrationAssociation got {} {}",
                integrated.status, integrated.body
            );
        }
        if *torn_down {
            let name = function_name_of(scanner.expect("the torn-down row names a scanner"));
            let deleted = delete_function(&router, name).await;
            assert_eq!(
                deleted, 204,
                "case {case:?}: DeleteFunction {name} got HTTP {deleted}"
            );
        }
        let (_, connection_token) = start_chat(&router, &instance_id, &flow_id).await;
        share_file(&router, &connection_token, "report.txt", "the same bytes").await;

        let held = transcript_attachments(&router, &connection_token).await;
        let expected = vec![("report.txt".to_string(), (*verdict).to_string())];
        assert_eq!(
            held, expected,
            "case {case:?}: expected {expected:?}, got {held:?}"
        );
    }
}

/// RULE (when the integration takes effect): the scan a file is held to is the instance's
/// configuration AS IT STANDS when the upload is confirmed — so a chat already running when the
/// scanner is integrated has its next file scanned, and the files it shared before were held to
/// no scan.
#[tokio::test]
async fn a_running_chat_is_held_to_the_scanner_integrated_after_it_started() {
    let router = emulator();
    let (selective, _) = deploy_scanners(&router, "chat-attachment-scanners-running").await;
    let (instance_id, flow_id) = instance_with_a_flow(&router, "attachment-scan-running").await;
    allow_chat_files(&router, &instance_id).await;
    let (_, connection_token) = start_chat(&router, &instance_id, &flow_id).await;

    // Before the integration: this instance scans nothing, so even the file the scanner would
    // turn away is approved.
    let before = format!("{BLOCKED}-before.txt");
    share_file(&router, &connection_token, &before, "the same bytes").await;
    let held = transcript_attachments(&router, &connection_token).await;
    assert_eq!(
        held,
        vec![(before.clone(), APPROVED.to_string())],
        "before the scanner is integrated the chat is held to no scan, got {held:?}"
    );

    let integrated = integrate_scanner(&router, &instance_id, &selective).await;
    assert_eq!(
        integrated.status, 200,
        "CreateIntegrationAssociation got {} {}",
        integrated.status, integrated.body
    );

    // Afterwards, on the SAME chat: the identical kind of file is scanned and turned away, and
    // one the scanner allows is approved.
    let blocked = format!("{BLOCKED}-after.txt");
    share_file(&router, &connection_token, &blocked, "the same bytes").await;
    share_file(&router, &connection_token, "after.txt", "the same bytes").await;
    let mut expected = vec![
        (before, APPROVED.to_string()),
        (blocked, REJECTED.to_string()),
        ("after.txt".to_string(), APPROVED.to_string()),
    ];
    expected.sort();
    let held = transcript_attachments(&router, &connection_token).await;
    assert_eq!(
        held, expected,
        "expected the running chat to hold {expected:?}, got {held:?}"
    );
}
