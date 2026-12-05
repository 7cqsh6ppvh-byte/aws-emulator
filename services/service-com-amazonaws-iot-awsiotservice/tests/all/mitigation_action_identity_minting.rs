// SPDX-License-Identifier: CC0-1.0

//! THE IDENTITY OF A MITIGATION ACTION, over the wire: minted once, unique to the record,
//! and reported unchanged by every member of the Device Defender mitigation-action family.
//!
//! RULE under test, stated for the plane rather than for one operation: the identifier this
//! control plane mints for a record is drawn when the record comes into existence, belongs
//! to that record alone — no other record of the plane is ever handed the same value — and
//! is then what every operation reporting that record's identity reports, byte for byte,
//! however often the record is read and however many times its contents change. A read
//! mints nothing, an update re-identifies nothing, and a name a delete freed is a NEW
//! record with a newly drawn identity.
//!
//! `CreateMitigationAction$actionId` is "A unique identifier for the new mitigation action"
//! and `MitigationActionId` is a plain string — no `@length` and no `@pattern`
//! (`smithy_query(query="shape",shape="MitigationActionId")`) — so UNIQUENESS and STABILITY
//! are what the member promises, and they are what is asserted here; the value itself is
//! drawn per record and per run, in the canonical lowercase hyphenated version-4 UUID form
//! this plane mints every identifier in.
//!
//! The tables span what the rule generalises over: the modelled `MitigationActionType`s (one
//! row each, so the rule is read over every kind of change an action can define), the number
//! of records the account holds, and the number of times one record is read and updated.
//! Every case drives the real wire path — `MultiServiceRouter::dispatch` over a restJson1
//! request signed for the `iot` signing name — so what is asserted is what an AWS SDK client
//! would see.

use std::collections::BTreeSet;
use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_iot_awsiotservice::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The region every request in this suite is signed for. No assertion depends on it: an id
/// is not region-scoped.
const REGION: &str = "eu-west-1";

/// The role the actions in this suite are created with.
const ROLE_ARN: &str = "arn:aws:iam::000000000000:role/device-defender-mitigation";

/// Another well-formed role ARN, so an update can change the role the action is applied
/// with and the change be visible in the next read.
const REPLACEMENT_ROLE_ARN: &str = "arn:aws:iam::000000000000:role/device-defender-standby";

/// How many records the uniqueness table creates, well inside the plane's ceiling on an
/// account's mitigation actions.
const RECORDS: usize = 36;

/// One kind of change an action can define: the parameters a create stores, and parameters
/// of the SAME type carrying a different value, so an update of the record is observable.
struct TypeRow {
    /// What this row is, for the assertion messages.
    case: &'static str,
    /// The `actionParams` the record is created with.
    created: Value,
    /// The `actionParams` an update replaces them with — the same type, another value where
    /// the type's parameters admit one.
    updated: Value,
}

/// One row per modelled `MitigationActionType`
/// (`smithy_query(query="shape",shape="MitigationActionParams")`): the member of
/// `MitigationActionParams` that is set IS the type of change the action defines, so the
/// six rows are the six types.
fn type_rows() -> Vec<TypeRow> {
    vec![
        TypeRow {
            case: "UPDATE_DEVICE_CERTIFICATE",
            created: json!({ "updateDeviceCertificateParams": { "action": "DEACTIVATE" } }),
            updated: json!({ "updateDeviceCertificateParams": { "action": "DEACTIVATE" } }),
        },
        TypeRow {
            case: "UPDATE_CA_CERTIFICATE",
            created: json!({ "updateCACertificateParams": { "action": "DEACTIVATE" } }),
            updated: json!({ "updateCACertificateParams": { "action": "DEACTIVATE" } }),
        },
        TypeRow {
            case: "ADD_THINGS_TO_THING_GROUP",
            created: json!({ "addThingsToThingGroupParams": {
                "thingGroupNames": ["quarantine"],
                "overrideDynamicGroups": true,
            } }),
            updated: json!({ "addThingsToThingGroupParams": {
                "thingGroupNames": ["quarantine", "review"],
                "overrideDynamicGroups": false,
            } }),
        },
        TypeRow {
            case: "REPLACE_DEFAULT_POLICY_VERSION",
            created: json!({ "replaceDefaultPolicyVersionParams": {
                "templateName": "BLANK_POLICY",
            } }),
            updated: json!({ "replaceDefaultPolicyVersionParams": {
                "templateName": "BLANK_POLICY",
            } }),
        },
        TypeRow {
            case: "ENABLE_IOT_LOGGING",
            created: json!({ "enableIoTLoggingParams": {
                "roleArnForLogging": ROLE_ARN,
                "logLevel": "WARN",
            } }),
            updated: json!({ "enableIoTLoggingParams": {
                "roleArnForLogging": ROLE_ARN,
                "logLevel": "ERROR",
            } }),
        },
        TypeRow {
            case: "PUBLISH_FINDING_TO_SNS",
            created: json!({ "publishFindingToSnsParams": {
                "topicArn": "arn:aws:sns:eu-west-1:000000000000:defender-findings",
            } }),
            updated: json!({ "publishFindingToSnsParams": {
                "topicArn": "arn:aws:sns:eu-west-1:000000000000:defender-escalations",
            } }),
        },
    ]
}

/// One emulator: the shared engine plus a router with this service mounted, reached the way
/// the production router reaches it.
struct Emulator {
    router: MultiServiceRouter,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        router.set_request_authentication(false);
        router.register_service(EmulatedService::new(engine));
        Self { router }
    }

    async fn dispatch(&self, method: &str, action_name: &str, body: Option<&Value>) -> Reply {
        let host = format!("iot.{REGION}.amazonaws.com");
        let payload = body.map_or_else(Bytes::new, |value| Bytes::from(value.to_string()));
        let request = http::Request::builder()
            .method(method)
            .uri(format!(
                "https://{host}/mitigationactions/actions/{action_name}"
            ))
            .header("host", host)
            .header("content-type", "application/json")
            // The credential scope names the `iot` signing name the model's `aws.auth#sigv4`
            // trait declares, which is what routes the request.
            .header(
                "authorization",
                format!(
                    "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/iot/aws4_request, \
                     SignedHeaders=host, Signature=0123456789abcdef"
                ),
            )
            .body(payload)
            .expect("the mitigation-action request is well formed");
        Reply::of(self.router.dispatch(request).await)
    }

    /// `CreateMitigationAction`, bound to `POST /mitigationactions/actions/{actionName}`.
    async fn create(&self, action_name: &str, role_arn: &str, params: &Value) -> Reply {
        self.dispatch(
            "POST",
            action_name,
            Some(&json!({ "roleArn": role_arn, "actionParams": params })),
        )
        .await
    }

    /// `DescribeMitigationAction`, bound to `GET /mitigationactions/actions/{actionName}`.
    async fn describe(&self, action_name: &str) -> Reply {
        self.dispatch("GET", action_name, None).await
    }

    /// `UpdateMitigationAction`, bound to `PATCH /mitigationactions/actions/{actionName}`.
    async fn update(&self, action_name: &str, body: &Value) -> Reply {
        self.dispatch("PATCH", action_name, Some(body)).await
    }

    /// `DeleteMitigationAction`, bound to `DELETE /mitigationactions/actions/{actionName}`.
    async fn delete(&self, action_name: &str) -> Reply {
        self.dispatch("DELETE", action_name, None).await
    }

    /// The `actionId` a 200 response carries, requiring the call to have succeeded.
    async fn created_id(&self, case: &str, action_name: &str, params: &Value) -> String {
        let created = self.create(action_name, ROLE_ARN, params).await;
        assert_eq!(
            created.status,
            200,
            "case {case}: expected 200 from the create, got {} body {}",
            created.status,
            created.text()
        );
        created.id(case)
    }
}

/// A dispatched response, reduced to what the assertions read.
struct Reply {
    status: u16,
    body: Bytes,
}

impl Reply {
    fn of(response: http::Response<Bytes>) -> Self {
        Self {
            status: response.status().as_u16(),
            body: response.into_body(),
        }
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).to_string()
    }

    fn json(&self) -> Value {
        serde_json::from_slice(&self.body)
            .unwrap_or_else(|e| panic!("response body is not JSON ({e}): {}", self.text()))
    }

    /// The `actionId` this response reports.
    fn id(&self, case: &str) -> String {
        self.json()["actionId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case}: no actionId in {}", self.text()))
            .to_string()
    }
}

/// Whether `value` is a canonical lowercase hyphenated version-4 UUID: five groups of
/// lowercase hexadecimal, 8-4-4-4-12, the form this control plane mints its identifiers in.
///
/// Written out here rather than read off the implementation, so a change to how an id is
/// minted cannot leave a case green.
fn is_canonical_identifier(value: &str) -> bool {
    let groups: Vec<&str> = value.split('-').collect();
    groups.len() == 5
        && groups.iter().zip([8usize, 4, 4, 4, 12]).all(|(group, width)| {
            group.chars().count() == width
                && group.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f'))
        })
}

/// RULE: the identity a create mints is reported, byte for byte, by every member of the
/// family that reports one — a repeat create of the same action, every read, and every
/// update — while the record's own contents change under it.
#[tokio::test]
async fn every_member_of_the_family_reports_the_identity_the_create_minted() {
    let emulator = Emulator::new();
    let mut issued: BTreeSet<String> = BTreeSet::new();

    for TypeRow {
        case,
        created,
        updated,
    } in type_rows()
    {
        let action_name = format!("identity-of-{}", case.to_lowercase().replace('_', "-"));
        let minted = emulator.created_id(case, &action_name, &created).await;
        assert!(
            is_canonical_identifier(&minted),
            "case {case}: expected the canonical identifier form, got {minted:?}"
        );
        assert!(
            issued.insert(minted.clone()),
            "case {case}: expected an identity no other record holds, got the \
             already-issued {minted:?}"
        );

        // A second create asking for the action the record holds mints nothing: it answers
        // from the record, so the identity it reports is the one the first create minted.
        let repeat = emulator.create(&action_name, ROLE_ARN, &created).await;
        assert_eq!(
            repeat.status,
            200,
            "case {case}: expected 200 from the repeat create, got {} body {}",
            repeat.status,
            repeat.text()
        );
        assert_eq!(
            repeat.id(case),
            minted,
            "case {case}: expected the repeat create to report the stored identity, got {}",
            repeat.text()
        );

        // Reads report the stored identity and mint nothing, so any number of them is one
        // value rather than one per call.
        for read in 1..=3 {
            let described = emulator.describe(&action_name).await;
            assert_eq!(
                described.status,
                200,
                "case {case} read {read}: expected 200 from the read, got {} body {}",
                described.status,
                described.text()
            );
            assert_eq!(
                described.id(case),
                minted,
                "case {case} read {read}: expected the identity the create minted, got {}",
                described.text()
            );
        }

        // The record's CONTENTS change under its identity: one update replaces the role the
        // action is applied with, the next the parameters it applies. Each update reports
        // the create's identity, each following read reports it too, and the member the
        // update named is the one the read comes back with — so the record moved while its
        // identity stood.
        for (step, body, member, expected) in [
            (
                "the role replaced",
                json!({ "roleArn": REPLACEMENT_ROLE_ARN }),
                "roleArn",
                json!(REPLACEMENT_ROLE_ARN),
            ),
            (
                "the parameters replaced",
                json!({ "actionParams": updated }),
                "actionParams",
                updated.clone(),
            ),
        ] {
            let applied = emulator.update(&action_name, &body).await;
            assert_eq!(
                applied.status,
                200,
                "case {case} with {step}: expected 200 from the update, got {} body {}",
                applied.status,
                applied.text()
            );
            assert_eq!(
                applied.id(case),
                minted,
                "case {case} with {step}: expected the update to report the identity the \
                 create minted, got {}",
                applied.text()
            );
            let described = emulator.describe(&action_name).await;
            assert_eq!(
                described.json()[member],
                expected,
                "case {case} with {step}: expected the read to report the updated {member}, \
                 got {}",
                described.text()
            );
            assert_eq!(
                described.id(case),
                minted,
                "case {case} with {step}: expected the read after the update to report the \
                 identity the create minted, got {}",
                described.text()
            );
        }
    }
}

/// RULE, read along the other axis: every record of the plane carries an identity no other
/// record is ever handed — including a record created under a name a delete just freed.
#[tokio::test]
async fn no_two_records_are_ever_handed_the_same_identity() {
    let emulator = Emulator::new();
    let rows = type_rows();
    let mut issued: BTreeSet<String> = BTreeSet::new();
    let mut characters: BTreeSet<char> = BTreeSet::new();
    let mut names: Vec<String> = Vec::new();

    // Many records, cycling through every modelled type of change, so what is read here is
    // the plane's minting over a populated account rather than over one record.
    for index in 0..RECORDS {
        let row = &rows[index % rows.len()];
        let action_name = format!("identity-batch-{index:02}");
        let case = format!("{} as {}", action_name, row.case);
        let minted = emulator.created_id(&case, &action_name, &row.created).await;
        assert!(
            is_canonical_identifier(&minted),
            "case {case}: expected the canonical identifier form, got {minted:?}"
        );
        assert!(
            issued.insert(minted.clone()),
            "case {case}: expected an identity no other record holds, got the \
             already-issued {minted:?}"
        );
        characters.extend(minted.chars().filter(|character| *character != '-'));
        names.push(action_name);
    }
    assert_eq!(
        issued.len(),
        RECORDS,
        "expected one identity per record, got {} for {RECORDS} records",
        issued.len()
    );

    // The CLASS is spanned, read over every identity minted above: a draw that only ever
    // produced digits (or only letters) would be a narrower class than the one this plane
    // mints in, so both halves of the hexadecimal alphabet have to occur.
    for (class, present) in [
        ("a digit", char::is_ascii_digit as fn(&char) -> bool),
        (
            "a letter a-f",
            (|character: &char| ('a'..='f').contains(character)) as fn(&char) -> bool,
        ),
    ] {
        assert!(
            characters.iter().any(present),
            "case {class}: expected the minted identities to draw on it, got the characters \
             {characters:?}"
        );
    }

    // A name a delete freed and a create took again is a NEW record: it is handed a freshly
    // drawn identity, not the deleted record's, and the read reports that new one.
    for action_name in names.iter().take(rows.len()) {
        let case = format!("{action_name} recreated");
        let deleted = emulator.delete(action_name).await;
        assert_eq!(
            deleted.status,
            200,
            "case {case}: expected 200 from the delete, got {} body {}",
            deleted.status,
            deleted.text()
        );
        let recreated = emulator
            .created_id(&case, action_name, &rows[0].created)
            .await;
        assert!(
            is_canonical_identifier(&recreated),
            "case {case}: expected the canonical identifier form, got {recreated:?}"
        );
        assert!(
            issued.insert(recreated.clone()),
            "case {case}: expected a freshly drawn identity, got the already-issued \
             {recreated:?}"
        );
        let described = emulator.describe(action_name).await;
        assert_eq!(
            described.id(&case),
            recreated,
            "case {case}: expected the read to report the new record's identity, got {}",
            described.text()
        );
    }
}
