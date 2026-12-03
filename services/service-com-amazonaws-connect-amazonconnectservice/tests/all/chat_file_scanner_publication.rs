// SPDX-License-Identifier: CC0-1.0

//! The FILE SCANNER an instance holds its chat files to: which integration association is one,
//! and what `CreateIntegrationAssociation` publishes onto the chat sessions the Connect
//! Participant Service serves.
//!
//! RULE: an instance's chats are scanned by the integration association of the `FILE_SCANNER`
//! type whose `IntegrationArn` names a Lambda FUNCTION — a scanner is a function that is
//! invoked for each file, so an association of that type pointing at any other kind of
//! resource, and an association of any other type, scans nothing — and that scanner is
//! published onto the chat sessions that service serves, the chats already running included,
//! in the Region its own ARN names or the instance's own where the ARN names none.
//!
//! The rows span what the rule generalises over: four forms of function ARN (a function, a
//! published version of one, a function of another Region, one whose ARN names no Region), two
//! targets that are not functions, another integration type carrying a function, and an
//! instance with no association at all.
//!
//! What a chat's scanner then DOES with a file belongs to the service that confirms an upload,
//! so it is proved where both services and Lambda are mounted together
//! (`core/router/tests/all/connect_chat_attachment_scanner_verdict.rs`).

use serde_json::json;
use service_com_amazonaws_connect_amazonconnectservice::state as connect_state;

use super::contact_media_processing::instance_with_a_chat;
use super::harness::{Answer, Connect};

/// The Region every request of this suite is signed for, as [`Connect::new`] signs them.
const REGION: &str = "us-east-1";

/// The account id every emulated ARN carries (`engine::EMULATOR_ACCOUNT_ID`).
const ACCOUNT: &str = "000000000000";

/// The two `IntegrationType` members below are from the model's own enum
/// (`smithy_query(query="shape",shape="IntegrationType")`): the one whose target scans the
/// instance's attached files, and one other that carries a function too.
const FILE_SCANNER: &str = "FILE_SCANNER";
/// See [`FILE_SCANNER`].
const MESSAGE_PROCESSOR: &str = "MESSAGE_PROCESSOR";

impl Connect {
    /// `CreateIntegrationAssociation`: `PUT /instance/{InstanceId}/integration-associations`.
    async fn associate(
        &self,
        instance_id: &str,
        integration_type: &str,
        integration_arn: &str,
    ) -> Answer {
        self.send_answer(
            "PUT",
            &format!("/instance/{instance_id}/integration-associations"),
            Some(json!({
                "IntegrationType": integration_type,
                "IntegrationArn": integration_arn,
            })),
        )
        .await
    }
}

/// The scanner PUBLISHED onto the chat session the Connect Participant Service serves for
/// `contact_id`, as `(the function it invokes, the Region it invokes it in)` — which is what the
/// operation that confirms an upload reads.
fn published_scanner(connect: &Connect, contact_id: &str) -> Option<(String, String)> {
    let sessions = connect_state::chat_session_state(connect.engine())
        .expect("the shared in-memory engine carries the chat-session store");
    let store = sessions.lock();
    let session = store
        .sessions
        .get(contact_id)
        .unwrap_or_else(|| panic!("the chat-session store holds the session of {contact_id}"));
    session
        .file_scanner
        .as_ref()
        .map(|scanner| (scanner.scanner_arn.clone(), scanner.region.clone()))
}

/// One row of the table below: an instance's single integration association, and the scanner
/// the chats of that instance are then handed.
struct Row {
    /// What this row is a case of, named in every assertion.
    case: &'static str,
    /// The `IntegrationType` the association is made under.
    integration_type: &'static str,
    /// The `IntegrationArn` it points at.
    integration_arn: String,
    /// The scanner the chat session is handed afterwards, as `(the function it invokes, the
    /// Region it invokes it in)`, and `None` for an association that scans nothing.
    scanner: Option<(String, String)>,
}

/// A row naming `integration_arn` under `integration_type`, handed the scanner `scanner`.
fn row(
    case: &'static str,
    integration_type: &'static str,
    integration_arn: String,
    scanner: Option<(String, String)>,
) -> Row {
    Row {
        case,
        integration_type,
        integration_arn,
        scanner,
    }
}

/// A function ARN of `name`, in `region` (empty for an ARN that names no Region).
fn function_arn(region: &str, name: &str) -> String {
    format!("arn:aws:lambda:{region}:{ACCOUNT}:function:{name}")
}

/// RULE: the association that scans an instance's chat files is the one of the file-scanner
/// type whose target is a function, and it is published onto that instance's chat sessions in
/// the Region it is invoked in.
#[tokio::test]
async fn a_file_scanner_association_is_published_onto_the_chat_session() {
    let rows: Vec<Row> = vec![
        row(
            "a function of the request's own Region",
            FILE_SCANNER,
            function_arn(REGION, "attachment-scanner"),
            Some((
                function_arn(REGION, "attachment-scanner"),
                REGION.to_string(),
            )),
        ),
        row(
            "a published version of a function",
            FILE_SCANNER,
            function_arn(REGION, "attachment-scanner:7"),
            Some((
                function_arn(REGION, "attachment-scanner:7"),
                REGION.to_string(),
            )),
        ),
        row(
            "a function of another Region",
            FILE_SCANNER,
            function_arn("eu-west-2", "attachment-scanner"),
            Some((
                function_arn("eu-west-2", "attachment-scanner"),
                "eu-west-2".to_string(),
            )),
        ),
        row(
            "a function whose ARN names no Region",
            FILE_SCANNER,
            function_arn("", "attachment-scanner"),
            Some((function_arn("", "attachment-scanner"), REGION.to_string())),
        ),
        row(
            "a Lambda layer rather than a function",
            FILE_SCANNER,
            format!("arn:aws:lambda:{REGION}:{ACCOUNT}:layer:scanners:1"),
            None,
        ),
        row(
            "another service's resource entirely",
            FILE_SCANNER,
            format!("arn:aws:voiceid:{REGION}:{ACCOUNT}:domain/EXAMPLE1234567890"),
            None,
        ),
        row(
            "a function under another integration type",
            MESSAGE_PROCESSOR,
            function_arn(REGION, "message-processor"),
            None,
        ),
    ];
    for (index, expected) in rows.iter().enumerate() {
        let case = expected.case;
        // One instance per row, so what each row's chat is handed is that row's own doing.
        let connect = Connect::new();
        let (instance_id, contact_id) =
            instance_with_a_chat(&connect, &format!("file-scanner-{index}")).await;
        assert_eq!(
            published_scanner(&connect, &contact_id),
            None,
            "case {case:?}: a chat of an instance with no association is handed no scanner"
        );

        let created = connect
            .associate(
                &instance_id,
                expected.integration_type,
                &expected.integration_arn,
            )
            .await;
        assert_eq!(
            created.status, 200,
            "case {case:?}: CreateIntegrationAssociation got {} {}",
            created.status, created.body
        );
        let published = published_scanner(&connect, &contact_id);
        assert_eq!(
            published, expected.scanner,
            "case {case:?}: expected the chat session to be handed {:?}, got {published:?}",
            expected.scanner
        );
    }
}

/// RULE (when the publication happens): the scanner reaches every chat of the instance — the
/// ones already running when the association is made, and the ones started afterwards — and no
/// chat of another instance.
#[tokio::test]
async fn the_scanner_reaches_every_chat_of_its_own_instance() {
    let connect = Connect::new();
    let (instance_id, running) = instance_with_a_chat(&connect, "file-scanner-running").await;
    let (_, other_instance_chat) = instance_with_a_chat(&connect, "file-scanner-other").await;
    let scanner = function_arn(REGION, "attachment-scanner");

    let created = connect
        .associate(&instance_id, FILE_SCANNER, &scanner)
        .await;
    assert_eq!(
        created.status, 200,
        "CreateIntegrationAssociation got {} {}",
        created.status, created.body
    );
    let expected = Some((scanner.clone(), REGION.to_string()));
    let published = published_scanner(&connect, &running);
    assert_eq!(
        published, expected,
        "the chat already running is handed {expected:?}, got {published:?}"
    );
    assert_eq!(
        published_scanner(&connect, &other_instance_chat),
        None,
        "and a chat of another instance is handed none"
    );

    // A chat started after the association is handed the same scanner, from the instance's
    // configuration as it stands when the chat starts.
    let started = connect
        .send_answer(
            "PUT",
            "/contact/chat",
            Some(json!({
                "InstanceId": instance_id,
                "ContactFlowId": first_flow(&connect, &instance_id).await,
                "ParticipantDetails": { "DisplayName": "Customer Pat" },
            })),
        )
        .await;
    assert_eq!(
        started.status, 200,
        "StartChatContact got {} {}",
        started.status, started.body
    );
    let later = started.body["ContactId"]
        .as_str()
        .unwrap_or_else(|| panic!("StartChatContact answers a ContactId, got {}", started.body))
        .to_string();
    let published = published_scanner(&connect, &later);
    assert_eq!(
        published, expected,
        "the chat started afterwards is handed {expected:?}, got {published:?}"
    );
}

/// The id of the first inbound flow `instance_id` holds, which a chat is started on.
async fn first_flow(connect: &Connect, instance_id: &str) -> String {
    let flows = connect
        .send_answer(
            "GET",
            &format!("/contact-flows-summary/{instance_id}?contactFlowTypes=CONTACT_FLOW"),
            None,
        )
        .await;
    assert_eq!(
        flows.status, 200,
        "ListContactFlows got {} {}",
        flows.status, flows.body
    );
    flows.body["ContactFlowSummaryList"][0]["Id"]
        .as_str()
        .unwrap_or_else(|| panic!("the instance has a CONTACT_FLOW flow, got {}", flows.body))
        .to_string()
}
