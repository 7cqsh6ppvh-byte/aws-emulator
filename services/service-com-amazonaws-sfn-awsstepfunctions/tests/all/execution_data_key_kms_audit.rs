// SPDX-License-Identifier: CC0-1.0

//! The KMS call Step Functions makes for a state machine encrypted with a customer managed
//! key, in the account's event history.
//!
//! RULE: a call one service makes to ANOTHER service's API while serving a client's request
//! is recorded in the account's event history as a call of the service that was CALLED — its
//! `eventSource` and the called operation's `eventName` — carrying the CLIENT's own
//! `userIdentity` with `invokedBy` naming the calling service's principal, the parameters the
//! call was made with (the key it was made on, and the encryption context naming the resource
//! it was made for) and no key material at all. So starting an execution of a state machine on
//! a customer managed key leaves two records: the caller's own `states.amazonaws.com`
//! `StartExecution`, and the `kms.amazonaws.com` `GenerateDataKey` Step Functions made on that
//! state machine's key for it — "when the period expires, Step Functions will call
//! `GenerateDataKey`" (`EncryptionConfiguration$kmsDataKeyReusePeriodSeconds`), so a start
//! that re-uses the data key already in force makes no call and records none, and a state
//! machine on an Amazon Web Services owned key mints no data key of the account's at all.
//!
//! Only a suite spanning three services can pin this: Step Functions serves the start, KMS
//! owns the key the data key is drawn from and the usage it reports for it, and CloudTrail
//! reads the one log both record into — all three over ONE engine, as `core/router/src/lib.rs`
//! mounts them.
//!
//! The rows differ along what the rule generalises over rather than along the one recorded
//! call: the FORM the configuration names the key by (key ARN, key id, alias, alias ARN —
//! each of which must be recorded as the key KMS resolved), whether a start has to acquire a
//! data key at all, and the encryption type of the state machine.
//!
//! No row writes a key id, an event id or a request id: every one of those is generated per
//! run, so each is read from what the services answered.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// Step Functions' `X-Amz-Target` prefix, the `awsJson` version it speaks and its signing
/// name, which is what routes a request to it.
const SFN_TARGET_PREFIX: &str = "AWSStepFunctions";
const SFN_JSON_VERSION: &str = "1.0";
const SFN_SIGNING_NAME: &str = "states";

/// The same three for KMS (its service shape is `TrentService`).
const KMS_TARGET_PREFIX: &str = "TrentService";
const KMS_JSON_VERSION: &str = "1.1";
const KMS_SIGNING_NAME: &str = "kms";

/// The same three for CloudTrail.
const CLOUDTRAIL_TARGET_PREFIX: &str = "CloudTrail_20131101";
const CLOUDTRAIL_JSON_VERSION: &str = "1.1";
const CLOUDTRAIL_SIGNING_NAME: &str = "cloudtrail";

/// The Region every call below is signed for: a KMS key is a regional resource and a state
/// machine lives in the Region it was created in, so it is where every record is filed.
const REGION: &str = "us-west-2";

/// The account every ARN of this emulator carries.
const ACCOUNT: &str = engine::EMULATOR_ACCOUNT_ID;

/// The access key id every CLIENT call below is signed with — the credential whose identity
/// the records must name, Step Functions' own record and the record of the KMS call it made
/// for that caller alike.
const CALLER_ACCESS_KEY_ID: &str = "AKIDSFNKMSAUDIT";

/// A role ARN inside the modelled `Arn` length (1..256).
const ROLE_ARN: &str = "arn:aws:iam::000000000000:role/StepFunctionsRole";

/// A definition that succeeds immediately with a static result.
const HELLO_DEFINITION: &str =
    r#"{"StartAt":"Hello","States":{"Hello":{"Type":"Pass","Result":{"msg":"hi"},"End":true}}}"#;

/// The `eventSource` a record of a KMS call carries, whoever made the call, and — as
/// `invokedBy` — the service that made one for a caller of its own. Spelled out here rather
/// than imported, so a service that words either differently fails this suite.
const KMS_EVENT_SOURCE: &str = "kms.amazonaws.com";
const SFN_SERVICE_PRINCIPAL: &str = "states.amazonaws.com";

/// The KMS operation that MINTS the data key a state machine's execution data is sealed
/// under, as KMS's model names it, and the data key spec Step Functions asks for
/// (`GenerateDataKeyRequest$KeySpec`'s own value set is `AES_128 | AES_256`).
const GENERATE_DATA_KEY: &str = "GenerateDataKey";
const DATA_KEY_SPEC: &str = "AES_256";

/// The encryption-context entry every cryptographic call on a state machine's key is made
/// under: the state machine's own ARN, which is what a key policy or a grant conditioned on
/// `kms:EncryptionContext:<entry>` is decided against.
const STATE_MACHINE_CONTEXT_ENTRY: &str = "aws:states:stateMachineArn";

/// The two encryption types `EncryptionConfiguration$type` declares.
const CUSTOMER_MANAGED_KMS_KEY: &str = "CUSTOMER_MANAGED_KMS_KEY";
const AWS_OWNED_KEY: &str = "AWS_OWNED_KEY";

/// The `eventCategory` a management call is recorded under, which is what a lookup of event
/// history reports.
const MANAGEMENT_CATEGORY: &str = "Management";

/// The type CloudTrail names a KMS key by in an event's `Resources`.
const KMS_KEY_RESOURCE_TYPE: &str = "AWS::KMS::Key";

/// How wide a window the lookups below ask for, in seconds either side of the call. Generous
/// on purpose: the window exercises `StartTime` / `EndTime` and times nothing, so nothing here
/// depends on how fast the host runs.
const LOOKUP_WINDOW_SECONDS: i64 = 3_600;

/// How long a poll keeps looking before it gives up, and how often it looks again.
///
/// KMS begins reporting a key's last use a short span after the FIRST cryptographic operation
/// on it ("the tracking start date"), so the poll below waits for that REPORT rather than for
/// a length of wall clock: the deadline is generous and only bounds a wait that would
/// otherwise never end, so neither a slow nor a loaded host decides the outcome.
const POLL_DEADLINE: ::std::time::Duration = ::std::time::Duration::from_secs(120);
const POLL_INTERVAL: ::std::time::Duration = ::std::time::Duration::from_millis(25);

/// What one call answered: its status and its parsed body.
struct Answered {
    status: u16,
    body: Value,
}

/// Step Functions, KMS and CloudTrail over ONE shared engine, so the key a suite creates is
/// the key Step Functions draws a data key from and CloudTrail reads the one log both services
/// record into.
struct Emulator {
    router: MultiServiceRouter,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        // Signing is not the subject here, so requests are unauthenticated; the credential
        // scope is still carried, because it is what routes the request, names the Region it
        // was served in and names the identity its records carry.
        router.set_request_authentication(false);
        router.register_service(
            service_com_amazonaws_sfn_awsstepfunctions::EmulatedService::new(Arc::clone(&engine)),
        );
        router.register_service(
            service_com_amazonaws_kms_trentservice::EmulatedService::new(Arc::clone(&engine)),
        );
        router.register_service(
            service_com_amazonaws_cloudtrail_cloudtrail_20131101::EmulatedService::new(engine),
        );
        Self { router }
    }

    /// One `X-Amz-Target` RPC call, signed for [`REGION`] with [`CALLER_ACCESS_KEY_ID`].
    async fn rpc(
        &self,
        signing_name: &str,
        json_version: &str,
        target: &str,
        body: &Value,
    ) -> Answered {
        let authorization = format!(
            "AWS4-HMAC-SHA256 \
             Credential={CALLER_ACCESS_KEY_ID}/20260101/{REGION}/{signing_name}/aws4_request, \
             SignedHeaders=host;x-amz-target, Signature=0123456789abcdef"
        );
        let request = http::Request::builder()
            .method("POST")
            .uri("/")
            .header("host", format!("{signing_name}.{REGION}.amazonaws.com"))
            .header(
                "content-type",
                format!("application/x-amz-json-{json_version}"),
            )
            .header("x-amz-target", target)
            .header("authorization", authorization)
            .body(Bytes::from(
                serde_json::to_vec(body).expect("the request body serializes"),
            ))
            .expect("a well-formed request");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let bytes = response.into_body();
        let body = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap_or(Value::Null)
        };
        Answered { status, body }
    }

    /// One Step Functions call that has to be served.
    async fn step_functions(&self, case: &str, operation: &str, body: &Value) -> Value {
        let answered = self
            .rpc(
                SFN_SIGNING_NAME,
                SFN_JSON_VERSION,
                &format!("{SFN_TARGET_PREFIX}.{operation}"),
                body,
            )
            .await;
        assert_eq!(
            answered.status, 200,
            "case {case:?}: Step Functions {operation} must answer 200, got {} with {}",
            answered.status, answered.body
        );
        answered.body
    }

    /// One KMS call that has to be served.
    async fn kms(&self, case: &str, operation: &str, body: &Value) -> Value {
        let answered = self
            .rpc(
                KMS_SIGNING_NAME,
                KMS_JSON_VERSION,
                &format!("{KMS_TARGET_PREFIX}.{operation}"),
                body,
            )
            .await;
        assert_eq!(
            answered.status, 200,
            "case {case:?}: KMS {operation} must answer 200, got {} with {}",
            answered.status, answered.body
        );
        answered.body
    }

    /// One CloudTrail call that has to be served.
    async fn cloudtrail(&self, case: &str, operation: &str, body: &Value) -> Value {
        let answered = self
            .rpc(
                CLOUDTRAIL_SIGNING_NAME,
                CLOUDTRAIL_JSON_VERSION,
                &format!("{CLOUDTRAIL_TARGET_PREFIX}.{operation}"),
                body,
            )
            .await;
        assert_eq!(
            answered.status, 200,
            "case {case:?}: CloudTrail {operation} must answer 200, got {} with {}",
            answered.status, answered.body
        );
        answered.body
    }

    /// One customer managed KMS key, by its ARN.
    async fn kms_key(&self, case: &str) -> String {
        let created = self
            .kms(case, "CreateKey", &json!({ "KeySpec": "SYMMETRIC_DEFAULT" }))
            .await;
        string(case, &created["KeyMetadata"], "Arn")
    }

    /// Give `key` the alias `name`, so a configuration may name the key by it.
    async fn kms_alias(&self, case: &str, name: &str, key: &str) {
        self.kms(
            case,
            "CreateAlias",
            &json!({ "AliasName": name, "TargetKeyId": key }),
        )
        .await;
    }

    /// Create one state machine with `encryption` as its `encryptionConfiguration`, and answer
    /// its ARN.
    async fn state_machine(&self, case: &str, name: &str, encryption: Option<Value>) -> String {
        let mut body = json!({
            "name": name,
            "definition": HELLO_DEFINITION,
            "roleArn": ROLE_ARN,
        });
        if let Some(encryption) = encryption {
            body["encryptionConfiguration"] = encryption;
        }
        let created = self
            .step_functions(case, "CreateStateMachine", &body)
            .await;
        string(case, &created, "stateMachineArn")
    }

    /// Start one execution of `machine`.
    async fn start(&self, case: &str, machine: &str) -> String {
        let started = self
            .step_functions(
                case,
                "StartExecution",
                &json!({ "stateMachineArn": machine }),
            )
            .await;
        string(case, &started, "executionArn")
    }

    /// What the key itself reports about its last use, read again and again until the
    /// tracking reports one.
    ///
    /// A key reports no use until the tracking that records it has come up, which is a span
    /// after the first cryptographic operation on the key — so what is waited for is the
    /// REPORT, with a deadline that only keeps a failure from hanging.
    async fn last_usage(&self, case: &str, key: &str) -> Value {
        let since = ::std::time::Instant::now();
        loop {
            let usage = self
                .kms(case, "GetKeyLastUsage", &json!({ "KeyId": key }))
                .await;
            if usage["KeyLastUsage"]["Operation"].is_string() {
                return usage;
            }
            assert!(
                since.elapsed() < POLL_DEADLINE,
                "case {case:?}: the key's usage tracking never reported the use the mint made, \
                 the last read answered {usage}"
            );
            ::tokio::time::sleep(POLL_INTERVAL).await;
        }
    }

    /// Every `CloudTrailEvent` document `cloudtrail:LookupEvents` reports for one lookup
    /// attribute, over a window holding every call this suite makes.
    async fn looked_up(&self, case: &str, attribute_key: &str, attribute_value: &str) -> Vec<Value> {
        let now = ::std::time::SystemTime::now()
            .duration_since(::std::time::UNIX_EPOCH)
            .expect("a clock at or after the epoch")
            .as_secs() as i64;
        let answered = self
            .cloudtrail(
                case,
                "LookupEvents",
                &json!({
                    "LookupAttributes": [{
                        "AttributeKey": attribute_key,
                        "AttributeValue": attribute_value,
                    }],
                    "StartTime": now - LOOKUP_WINDOW_SECONDS,
                    "EndTime": now + LOOKUP_WINDOW_SECONDS,
                    "MaxResults": 50,
                }),
            )
            .await;
        answered["Events"]
            .as_array()
            .unwrap_or_else(|| {
                panic!("case {case:?}: LookupEvents reports an Events list, got {answered}")
            })
            .iter()
            .map(|event| {
                let document = event["CloudTrailEvent"].as_str().unwrap_or_else(|| {
                    panic!("case {case:?}: an event carries its CloudTrailEvent, got {event}")
                });
                serde_json::from_str(document).unwrap_or_else(|error| {
                    panic!("case {case:?}: CloudTrailEvent is JSON ({error}): {document}")
                })
            })
            .collect()
    }

    /// The `GenerateDataKey` records this service made for the state machine `machine`: the
    /// records of a KMS call, made by Step Functions, under the encryption context naming that
    /// state machine.
    async fn data_key_records(&self, case: &str, machine: &str) -> Vec<Value> {
        self.looked_up(case, "EventName", GENERATE_DATA_KEY)
            .await
            .into_iter()
            .filter(|record| {
                record["eventSource"] == json!(KMS_EVENT_SOURCE)
                    && record["userIdentity"]["invokedBy"] == json!(SFN_SERVICE_PRINCIPAL)
                    && record["requestParameters"]["encryptionContext"]
                        [STATE_MACHINE_CONTEXT_ENTRY]
                        == json!(machine)
            })
            .collect()
    }
}

/// A member of `value` as a string, or a panic naming the case — a record this suite reads a
/// generated id out of has to carry it.
fn string(case: &str, value: &Value, member: &str) -> String {
    value[member]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a {member} in {value}"))
        .to_string()
}

/// The ARN of the state machine `name` in this account and Region.
fn state_machine_arn(name: &str) -> String {
    format!("arn:aws:states:{REGION}:{ACCOUNT}:stateMachine:{name}")
}

/// Assert that the ONE record of the data key minted for `machine` on `key` states everything
/// the rule requires of it, and answer it.
fn assert_the_mint_is_recorded(case: &str, records: &[Value], machine: &str, key: &str) -> Value {
    assert_eq!(
        records.len(),
        1,
        "case {case:?}: expected exactly one {GENERATE_DATA_KEY} record for {machine}, got \
         {records:?}"
    );
    let record = records[0].clone();
    for (member, expected) in [
        ("eventSource", json!(KMS_EVENT_SOURCE)),
        ("eventName", json!(GENERATE_DATA_KEY)),
        ("awsRegion", json!(REGION)),
        ("eventCategory", json!(MANAGEMENT_CATEGORY)),
        // A cryptographic operation USES the key without changing anything the account holds.
        ("readOnly", json!(true)),
    ] {
        assert_eq!(
            record[member], expected,
            "case {case:?}: expected {member} {expected}, got {record}"
        );
    }
    // The CALLER's own identity, with the calling service named as the invoker: that pair is
    // what tells this record from one the client made itself.
    assert_eq!(
        record["userIdentity"]["invokedBy"],
        json!(SFN_SERVICE_PRINCIPAL),
        "case {case:?}: expected invokedBy {SFN_SERVICE_PRINCIPAL:?}, got {record}"
    );
    assert_eq!(
        record["userIdentity"]["accessKeyId"],
        json!(CALLER_ACCESS_KEY_ID),
        "case {case:?}: the record names the CALLER's credential, got {record}"
    );
    // The parameters the call was made with: the key KMS resolved, the data key spec, and the
    // encryption context naming the state machine the data key is for.
    let parameters = &record["requestParameters"];
    assert_eq!(
        parameters["keyId"],
        json!(key),
        "case {case:?}: expected the resolved key {key:?} in the parameters, got {record}"
    );
    assert_eq!(
        parameters["keySpec"],
        json!(DATA_KEY_SPEC),
        "case {case:?}: expected keySpec {DATA_KEY_SPEC:?}, got {record}"
    );
    assert_eq!(
        parameters["encryptionContext"],
        json!({ STATE_MACHINE_CONTEXT_ENTRY: machine }),
        "case {case:?}: expected the state machine's own encryption context, got {record}"
    );
    // The key the call was made on, as a lookup by resource selects the record on.
    let resource = &record["resources"][0];
    for (member, expected) in [("ARN", json!(key)), ("type", json!(KMS_KEY_RESOURCE_TYPE))] {
        assert_eq!(
            resource[member], expected,
            "case {case:?}: expected the record to name the key it was made on ({member} \
             {expected}), got {record}"
        );
    }
    // No record of a cryptographic operation carries key material.
    assert!(
        record["responseElements"].is_null(),
        "case {case:?}: a record of a cryptographic call carries no answer, got {record}"
    );
    let document = record.to_string();
    // No material, under any of the names a KMS answer carries one by.
    for forbidden in ["Plaintext", "plaintext", "CiphertextBlob"] {
        assert!(
            !document.contains(forbidden),
            "case {case:?}: expected no {forbidden:?} in the record, got {document}"
        );
    }
    record
}

/// Starting an execution of a state machine on a customer managed key records the
/// `GenerateDataKey` Step Functions made on that key for the caller, however the
/// configuration named the key — and the key itself reports that very call as its last use.
///
/// The rows are the four reference forms `kmsKeyId` accepts ("an alias, alias ARN, key ID, or
/// key ARN of a symmetric encryption KMS key"), which are four ways of naming ONE key: the
/// record names the key KMS resolved in every one of them, because that is the key the data
/// key was drawn from.
#[tokio::test]
async fn a_start_records_the_data_key_step_functions_minted_for_the_state_machine() {
    let emulator = Emulator::new();
    let key = emulator.kms_key("setup").await;
    let key_id = key
        .rsplit('/')
        .next()
        .expect("a key ARN carries its key id")
        .to_string();
    emulator.kms_alias("setup", "alias/sfn-audit", &key).await;
    let alias_arn = format!("arn:aws:kms:{REGION}:{ACCOUNT}:alias/sfn-audit");

    // (case, the state machine name, the reference form the configuration names the key by)
    let forms = [
        ("the key named by key ARN", "audit-by-arn", key.clone()),
        ("the key named by key id", "audit-by-id", key_id),
        (
            "the key named by alias",
            "audit-by-alias",
            "alias/sfn-audit".to_string(),
        ),
        ("the key named by alias ARN", "audit-by-alias-arn", alias_arn),
    ];

    for (case, name, reference) in forms {
        let machine = emulator
            .state_machine(
                case,
                name,
                Some(json!({
                    "type": CUSTOMER_MANAGED_KMS_KEY,
                    "kmsKeyId": reference,
                })),
            )
            .await;
        assert_eq!(
            machine,
            state_machine_arn(name),
            "case {case:?}: the created state machine carries the ARN its name determines"
        );
        emulator.start(case, &machine).await;

        let records = emulator.data_key_records(case, &machine).await;
        let record = assert_the_mint_is_recorded(case, &records, &machine, &key);

        // The other surface the same call is reported on: the key's own usage tracking names
        // the operation, the request the call was answered under and the event it was recorded
        // in — so a client holding either finds the other.
        let usage = emulator.last_usage(case, &key).await;
        let last = &usage["KeyLastUsage"];
        assert_eq!(
            last["Operation"],
            json!(GENERATE_DATA_KEY),
            "case {case:?}: expected the key's last use to be the mint, got {usage}"
        );
        assert_eq!(
            last["KmsRequestId"], record["requestID"],
            "case {case:?}: the usage record and event history name ONE request, got {usage} \
             and {record}"
        );
        assert_eq!(
            last["CloudTrailEventId"], record["eventID"],
            "case {case:?}: the usage record names the event the call was recorded in, got \
             {usage} and {record}"
        );
    }
}

/// A start that re-uses the data key already in force makes no call, so it records none; a
/// state machine on an Amazon Web Services owned key mints no data key of the account's at
/// all, so no start of it records one either.
///
/// The rows differ along whether the start had to acquire a data key: the first start of a
/// customer-managed machine (which does), the starts after it inside
/// `kmsDataKeyReusePeriodSeconds` (which do not), and every start of an
/// `AWS_OWNED_KEY` machine, spelled out and left out.
#[tokio::test]
async fn only_a_start_that_acquires_a_data_key_records_a_call() {
    let emulator = Emulator::new();
    let key = emulator.kms_key("setup").await;

    let case = "the starts of one customer-managed state machine";
    let machine = emulator
        .state_machine(
            case,
            "audit-reuse",
            Some(json!({
                "type": CUSTOMER_MANAGED_KMS_KEY,
                "kmsKeyId": key,
                // The published minimum of the modelled 60..900 range, so the window every
                // start below falls inside is the shortest the member admits.
                "kmsDataKeyReusePeriodSeconds": 60,
            })),
        )
        .await;
    for start in 1..=4 {
        emulator.start(&format!("{case}, start {start}"), &machine).await;
        let records = emulator.data_key_records(case, &machine).await;
        assert_eq!(
            records.len(),
            1,
            "case {case:?}: expected the first start alone to record a mint, got {} records \
             after start {start}: {records:?}",
            records.len()
        );
    }
    assert_the_mint_is_recorded(case, &emulator.data_key_records(case, &machine).await, &machine, &key);

    // (case, the state machine name, the configuration)
    let owned = [
        (
            "the Amazon Web Services owned key spelled out",
            "audit-owned",
            Some(json!({ "type": AWS_OWNED_KEY })),
        ),
        ("no encryption configuration at all", "audit-default", None),
    ];
    for (case, name, encryption) in owned {
        let machine = emulator.state_machine(case, name, encryption).await;
        for start in 1..=2 {
            emulator.start(&format!("{case}, start {start}"), &machine).await;
        }
        let records = emulator.data_key_records(case, &machine).await;
        assert!(
            records.is_empty(),
            "case {case:?}: a state machine on an Amazon Web Services owned key mints no data \
             key of the account's, got {records:?}"
        );
    }
}
