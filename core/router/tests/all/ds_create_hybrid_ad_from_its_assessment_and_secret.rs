// SPDX-License-Identifier: CC0-1.0

//! `CreateHybridAD`: the hybrid directory Directory Service creates from the ASSESSMENT that
//! validated a self-managed AD environment and the SECRETS MANAGER secret holding the
//! service-account credentials the hybrid domain controllers join that domain with.
//!
//! RULE: the create is authorised by the credentials the named secret's AWSCURRENT version
//! holds — "the secret must contain key-value pairs with keys matching
//! customerAdAdminDomainUsername and customerAdAdminDomainPassword", and "this secret is used
//! once and not stored" (`CreateHybridADRequest$SecretArn`) — and it is created from the
//! named assessment, which has to exist and to have SUCCEEDED ("you must have a successful
//! directory assessment using StartADAssessment to validate your environment compatibility
//! before you use this operation"). A secret the owner of secrets will not hand the value
//! over for is refused as the `SecretArn` value that is not valid
//! (`InvalidParameterException`, naming the reference the request carried), one whose current
//! value does not carry both entries with the modelled `ClientException` stating that
//! documented rule rather than in the owner's wording; an
//! `AssessmentId` naming no stored assessment with `EntityDoesNotExistException`; and a
//! served create reports a directory whose domain, placement and self-managed side are the
//! ones the assessment it names was run against.
//!
//! Why this suite lives beside the router rather than in the Directory Service crate: the
//! secret is Secrets Manager's resource, so the rule is only observable with that service
//! mounted beside Directory Service on ONE engine, the way the router mounts them. Every
//! secret a case names is one `secretsmanager:CreateSecret` really minted, and every refusal
//! below is read off the wire. The owning crate also still roots its integration tests at a
//! hand-declared `tests/all.rs`, which a fix may not edit, while the router's `tests/all/`
//! picks a new suite up with nothing to declare.
//!
//! The rows differ along what the rule generalises over: which entry of the secret document
//! is wrong (absent, renamed, cased differently, not a string, not a pair document at all,
//! binary-only), WHICH VERSION of the secret carries the good entries (AWSCURRENT versus
//! AWSPENDING), whether the secret is retrievable at all (held, scheduled for deletion,
//! restored, never created), the status of the assessment named (absent, in flight, settled,
//! successful), and the environment a served create is built from (two domains, two sets of
//! self-managed DNS servers and managed nodes, two placements, with and without tags).
//!
//! Model sources: `smithy_query(query="operation",operation="CreateHybridAD")` for the input,
//! the output and the error classes, and
//! `smithy_query(query="shape",shape="HybridSettingsDescription,DirectoryEdition")` for the
//! members the served create is read back through.

use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_directoryservice_directoryservice_20150416::state as ds_state;
use smithy_server_runtime::MultiServiceRouter;

/// The Region every request below is signed for.
const REGION: &str = "us-west-2";

/// The `X-Amz-Target` prefix each service names an operation under: its service shape's name.
const DS_TARGET_PREFIX: &str = "DirectoryService_20150416";
const SECRETS_TARGET_PREFIX: &str = "secretsmanager";

/// The two keys a hybrid create's secret has to carry, from
/// `CreateHybridADRequest$SecretArn`'s own documentation.
const USER_NAME_KEY: &str = "customerAdAdminDomainUsername";
const PASSWORD_KEY: &str = "customerAdAdminDomainPassword";

/// The sentence Directory Service refuses a secret whose current value does not carry both
/// documented entries with: the rule that documentation states.
fn entries_sentence() -> String {
    format!(
        "The secret must contain key-value pairs with keys matching {USER_NAME_KEY} and \
         {PASSWORD_KEY}."
    )
}

/// The sentence Directory Service refuses a `SecretArn` the service that OWNS secrets will
/// not hand a value over for with: the fixed, plural-tolerant prefix followed by the
/// reference(s) the request carried and a terminating full stop.
fn unresolvable_arns_sentence<'a>(secret_arns: impl IntoIterator<Item = &'a str>) -> String {
    let named = secret_arns.into_iter().collect::<Vec<&str>>().join(", ");
    format!("Invalid Secret ARN(s): {named}.")
}

/// A secret document carrying both documented entries, so the create gets past the secret.
fn good_document() -> String {
    json!({ USER_NAME_KEY: "carlos_salazar", PASSWORD_KEY: "ExamplePassword123!" }).to_string()
}

/// How long a polled read may take to report the condition a case waits for before it fails:
/// far longer than any span either service publishes, so a loaded or faster host decides
/// nothing.
const POLL_DEADLINE: Duration = Duration::from_secs(30);

/// How often such a read asks again, which only bounds how often the store is asked.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// Directory Service and Secrets Manager over ONE shared engine, as the production router
/// mounts them, with the engine handed back: a case that needs an assessment this emulator
/// cannot bring to `SUCCESS` through any operation seeds that record directly (see
/// [`successful_assessment`]).
fn emulator() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // These rows exercise handler behaviour, not request signing.
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_directoryservice_directoryservice_20150416::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(
        service_com_amazonaws_secretsmanager_secretsmanager::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    (router, engine)
}

/// One `awsJson1_1` call of either service: its status and the parsed body.
async fn call(
    router: &MultiServiceRouter,
    signing_name: &str,
    target_prefix: &str,
    operation: &str,
    body: Value,
) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("{signing_name}.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("{target_prefix}.{operation}"))
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{signing_name}\
                 /aws4_request, SignedHeaders=host;x-amz-target, Signature=0000"
            ),
        )
        .body(Bytes::from(
            serde_json::to_vec(&body).expect("the request body serializes"),
        ))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let payload = response.into_body();
    let parsed = if payload.is_empty() {
        json!({})
    } else {
        serde_json::from_slice(&payload)
            .unwrap_or_else(|_| json!({ "__unparsed": String::from_utf8_lossy(&payload) }))
    };
    (status, parsed)
}

/// One Directory Service call that must be served.
async fn ds(router: &MultiServiceRouter, operation: &str, body: Value, case: &str) -> Value {
    let (status, parsed) = call(router, "ds", DS_TARGET_PREFIX, operation, body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected {operation} to answer 200, got {status} with {parsed}"
    );
    parsed
}

/// One Secrets Manager call that must be served.
async fn secrets(router: &MultiServiceRouter, operation: &str, body: Value, case: &str) -> Value {
    let (status, parsed) = call(
        router,
        "secretsmanager",
        SECRETS_TARGET_PREFIX,
        operation,
        body,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected {operation} to answer 200, got {status} with {parsed}"
    );
    parsed
}

/// A required string member of a response body.
fn text(body: &Value, member: &str, case: &str) -> String {
    body[member]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a string {member}, got {body}"))
        .to_string()
}

/// A `ClientRequestToken` of the length the modelled `ClientRequestTokenType` admits
/// (32–64 characters), naming the version a write stores: Secrets Manager requires one on
/// every value it is given, and a version id is the caller's own
/// token.
fn version_token(label: &str) -> String {
    format!("{label:0>36}")
}

/// `CreateSecret` with `document` as its string value, answering the ARN Secrets Manager
/// minted — the ARN form the modelled `SecretArn` admits.
async fn create_secret(
    router: &MultiServiceRouter,
    name: &str,
    document: &str,
    case: &str,
) -> String {
    let created = secrets(
        router,
        "CreateSecret",
        json!({
            "Name": name,
            "SecretString": document,
            "ClientRequestToken": version_token("current"),
        }),
        case,
    )
    .await;
    text(&created, "ARN", case)
}

/// `CreateHybridAD`: its status, the wire error code (empty for a served call) and the
/// `Message` the refusal stated with the request-id suffix every Directory Service refusal
/// carries stripped off, so a case asserts on the sentence rather than on a per-call id.
async fn create_hybrid_ad(
    router: &MultiServiceRouter,
    secret_arn: &str,
    assessment_id: &str,
    tags: Option<Value>,
) -> (u16, String, String, Value) {
    let mut body = json!({ "SecretArn": secret_arn, "AssessmentId": assessment_id });
    if let Some(tags) = tags {
        body["Tags"] = tags;
    }
    let (status, parsed) = call(router, "ds", DS_TARGET_PREFIX, "CreateHybridAD", body).await;
    let code = parsed["__type"]
        .as_str()
        .unwrap_or_default()
        .rsplit('#')
        .next()
        .unwrap_or_default()
        .to_string();
    let message = parsed["Message"]
        .as_str()
        .unwrap_or_default()
        .split(" : RequestId: ")
        .next()
        .unwrap_or_default()
        .to_string();
    (status, code, message, parsed)
}

/// A well-formed `AssessmentId` the store holds no assessment for: the form the modelled
/// `^da-[0-9a-f]{18}$` pattern admits, so what refuses a case naming it is the lookup and
/// never the pattern.
const ABSENT_ASSESSMENT: &str = "da-0123456789abcdef01";

/// The sentence the lookup of an absent assessment is refused with.
fn no_such_assessment(assessment_id: &str) -> String {
    format!("Assessment Id {assessment_id} does not exist.")
}

/// Assert the create got PAST the secret: it reached the assessment lookup, which the
/// absent id above is refused by.
fn reached_the_assessment_lookup(
    answered: &(u16, String, String, Value),
    assessment_id: &str,
    case: &str,
) {
    let (status, code, message, parsed) = answered;
    assert_eq!(
        (*status, code.as_str()),
        (400, "EntityDoesNotExistException"),
        "case {case:?}: expected the create to reach the assessment lookup, got {status} \
         {code} with {parsed}"
    );
    assert_eq!(
        message,
        &no_such_assessment(assessment_id),
        "case {case:?}: expected the absent-assessment sentence, got {message:?}"
    );
}

/// Assert the create was refused for its SECRET, with the modelled error `class` and
/// `sentence`.
fn refused_for_the_secret(
    answered: &(u16, String, String, Value),
    class: &str,
    sentence: &str,
    case: &str,
) {
    let (status, code, message, parsed) = answered;
    assert_eq!(
        (*status, code.as_str()),
        (400, class),
        "case {case:?}: expected the secret refusal class {class}, got {status} {code} with \
         {parsed}"
    );
    assert_eq!(
        message, sentence,
        "case {case:?}: expected {sentence:?}, got {message:?}"
    );
}

#[tokio::test]
async fn the_secret_must_carry_both_documented_credential_entries() {
    // (case, the secret's current value, whether the create gets past the secret) — the rows
    // differ along WHICH entry is wrong: absent, renamed, cased differently, not a string,
    // and a value that is no pair document at all.
    let rows: [(&str, String, bool); 8] = [
        ("both documented entries", good_document(), true),
        (
            "both entries beside unrelated ones",
            json!({ "engine": "ad", USER_NAME_KEY: "u", PASSWORD_KEY: "p" }).to_string(),
            true,
        ),
        (
            "the password entry absent",
            json!({ USER_NAME_KEY: "u" }).to_string(),
            false,
        ),
        (
            "the user name entry absent",
            json!({ PASSWORD_KEY: "p" }).to_string(),
            false,
        ),
        (
            "the entries named as a database secret names them",
            json!({ "username": "u", "password": "p" }).to_string(),
            false,
        ),
        (
            "an entry differing only in case",
            json!({ "customeradadmindomainusername": "u", PASSWORD_KEY: "p" }).to_string(),
            false,
        ),
        (
            "an entry that is not a string",
            json!({ USER_NAME_KEY: 7, PASSWORD_KEY: "p" }).to_string(),
            false,
        ),
        ("a value that is no pair document", "not-json".to_string(), false),
    ];
    for (index, (case, document, admitted)) in rows.into_iter().enumerate() {
        let (router, _engine) = emulator();
        let secret_arn =
            create_secret(&router, &format!("hybrid-entries-{index}"), &document, case).await;
        let answered = create_hybrid_ad(&router, &secret_arn, ABSENT_ASSESSMENT, None).await;
        if admitted {
            reached_the_assessment_lookup(&answered, ABSENT_ASSESSMENT, case);
        } else {
            refused_for_the_secret(&answered, "ClientException", &entries_sentence(), case);
        }
    }
}

#[tokio::test]
async fn only_the_awscurrent_version_of_the_secret_authorises_the_create() {
    // "If you don't specify either a VersionStage or VersionId, Secrets Manager returns the
    // AWSCURRENT version" (`GetSecretValue`), so the credentials in force are the current
    // ones: good entries staged anywhere else authorise nothing, and bad entries staged
    // anywhere else refuse nothing. The rows differ along which version carries which value.
    let bad = json!({ "username": "u", "password": "p" }).to_string();
    let rows = [
        ("good entries staged AWSPENDING only", bad.clone(), good_document(), false),
        ("bad entries staged AWSPENDING only", good_document(), bad.clone(), true),
    ];
    for (index, (case, current, pending, admitted)) in rows.into_iter().enumerate() {
        let (router, _engine) = emulator();
        let name = format!("hybrid-stage-{index}");
        let secret_arn = create_secret(&router, &name, &current, case).await;
        secrets(
            &router,
            "PutSecretValue",
            json!({
                "SecretId": secret_arn,
                "ClientRequestToken": version_token("pending"),
                "SecretString": pending,
                "VersionStages": ["AWSPENDING"],
            }),
            case,
        )
        .await;
        let answered = create_hybrid_ad(&router, &secret_arn, ABSENT_ASSESSMENT, None).await;
        if admitted {
            reached_the_assessment_lookup(&answered, ABSENT_ASSESSMENT, case);
        } else {
            refused_for_the_secret(&answered, "ClientException", &entries_sentence(), case);
        }
    }
}

#[tokio::test]
async fn a_secret_whose_value_the_owner_withholds_is_refused_until_it_is_retrievable() {
    // A definite negative from the service that OWNS secrets is stated in the sentence that
    // service words it with: the account holds no such secret, or the secret it holds was
    // marked for deletion and its value can no longer be retrieved. The rows differ along
    // which negative it is, and the deletion row then RESTORES the secret, so what decides
    // the create is the secret's live state and not a decision cached from the first call.
    let case = "a secret the account does not hold";
    let (router, _engine) = emulator();
    let absent_secret =
        format!("arn:aws:secretsmanager:{REGION}:000000000000:secret:hybrid-absent-AbCdEf");
    let answered = create_hybrid_ad(&router, &absent_secret, ABSENT_ASSESSMENT, None).await;
    refused_for_the_secret(
        &answered,
        "InvalidParameterException",
        &unresolvable_arns_sentence([absent_secret.as_str()]),
        case,
    );

    let case = "a secret scheduled for deletion, then restored";
    let secret_arn = create_secret(&router, "hybrid-deleted", &good_document(), case).await;
    secrets(
        &router,
        "DeleteSecret",
        json!({ "SecretId": secret_arn, "RecoveryWindowInDays": 7 }),
        case,
    )
    .await;
    let answered = create_hybrid_ad(&router, &secret_arn, ABSENT_ASSESSMENT, None).await;
    refused_for_the_secret(
        &answered,
        "InvalidParameterException",
        &unresolvable_arns_sentence([secret_arn.as_str()]),
        case,
    );

    secrets(
        &router,
        "RestoreSecret",
        json!({ "SecretId": secret_arn }),
        case,
    )
    .await;
    let answered = create_hybrid_ad(&router, &secret_arn, ABSENT_ASSESSMENT, None).await;
    reached_the_assessment_lookup(&answered, ABSENT_ASSESSMENT, case);
}

/// How a row's `SecretArn` relates to the secrets the account holds.
enum Reference {
    /// A well-formed reference nothing was ever created under.
    NeverCreated,
    /// The created secret, scheduled for deletion, so its value can no longer be retrieved.
    ScheduledForDeletion,
    /// The created secret's reference with another Region's label in it \u2014 "an ARN naming
    /// another Region's secret names nothing here".
    AnotherRegion(&'static str),
    /// The created secret's reference with another account's id in it.
    AnotherAccount(&'static str),
    /// The created secret itself: retrievable, and carrying both documented entries.
    Retrievable,
}

/// `secret_arn` with its colon-separated field at `index` replaced by `value`: the ARN form
/// `arn:aws:secretsmanager:<region>:<account>:secret:<name>-<six characters>` the modelled
/// `SecretArn` pattern admits, whichever Region or account id it names.
fn with_arn_field(secret_arn: &str, index: usize, value: &str) -> String {
    let mut fields: Vec<&str> = secret_arn.splitn(7, ':').collect();
    fields[index] = value;
    fields.join(":")
}

#[tokio::test]
async fn an_unresolvable_secret_arn_is_refused_as_the_invalid_parameter_it_is() {
    // RULE: a `SecretArn` this account holds no retrievable secret for is a value of that
    // member which is not valid, so the create is refused with `InvalidParameterException`
    // whose message is the fixed prefix followed by the reference(s) the REQUEST carried \u2014
    // whatever it is that leaves the reference unresolvable. The rows differ along that:
    // nothing was ever created under it, the secret it names can no longer be retrieved, it
    // names another Region, or it names another account. The last row is the control: a
    // retrievable secret carrying both documented entries gets past the secret, so what is
    // refused above is the reference and not every call.
    let rows: [(&str, Reference, bool); 5] = [
        ("a reference nothing was created under", Reference::NeverCreated, false),
        (
            "a secret whose value can no longer be retrieved",
            Reference::ScheduledForDeletion,
            false,
        ),
        (
            "a reference naming another Region",
            Reference::AnotherRegion("eu-central-1"),
            false,
        ),
        (
            "a reference naming another account",
            Reference::AnotherAccount("123456789012"),
            false,
        ),
        ("a retrievable secret", Reference::Retrievable, true),
    ];
    for (index, (case, reference, admitted)) in rows.into_iter().enumerate() {
        let (router, _engine) = emulator();
        let held =
            create_secret(&router, &format!("hybrid-arn-{index}"), &good_document(), case).await;
        let named = match reference {
            Reference::NeverCreated => format!(
                "arn:aws:secretsmanager:{REGION}:000000000000:secret:hybrid-never-{index}-AbCdEf"
            ),
            Reference::ScheduledForDeletion => {
                secrets(
                    &router,
                    "DeleteSecret",
                    json!({ "SecretId": held, "RecoveryWindowInDays": 7 }),
                    case,
                )
                .await;
                held.clone()
            }
            Reference::AnotherRegion(region) => with_arn_field(&held, 3, region),
            Reference::AnotherAccount(account) => with_arn_field(&held, 4, account),
            Reference::Retrievable => held.clone(),
        };

        let answered = create_hybrid_ad(&router, &named, ABSENT_ASSESSMENT, None).await;
        if admitted {
            reached_the_assessment_lookup(&answered, ABSENT_ASSESSMENT, case);
            continue;
        }
        refused_for_the_secret(
            &answered,
            "InvalidParameterException",
            &unresolvable_arns_sentence([named.as_str()]),
            case,
        );
        // The reference the message names is the one the REQUEST carried, not the one the
        // account holds: a row that rewrote a field must not read the held ARN back.
        let (_, _, message, _) = &answered;
        assert!(
            message.contains(&named),
            "case {case:?}: expected the refused reference in the sentence, got {message:?}"
        );
        // A refused create persists nothing.
        let described = ds(&router, "DescribeDirectories", json!({}), case).await;
        let directories = described["DirectoryDescriptions"]
            .as_array()
            .map(Vec::len)
            .unwrap_or_default();
        assert_eq!(
            directories, 0,
            "case {case:?}: expected a refused create to leave no directory, got {described}"
        );
    }
}

#[tokio::test]
async fn the_named_assessment_must_exist_and_have_validated_the_environment() {
    let case = "an id the store holds no assessment for";
    let (router, _engine) = emulator();
    let secret_arn = create_secret(&router, "hybrid-assessments", &good_document(), case).await;
    for absent in [
        ABSENT_ASSESSMENT,
        "da-ffffffffffffffffff",
        "da-000000000000000000",
    ] {
        let answered = create_hybrid_ad(&router, &secret_arn, absent, None).await;
        reached_the_assessment_lookup(&answered, absent, &format!("{case}: {absent}"));
    }

    // An assessment this emulator really started: it is IN_PROGRESS while the run it owes is
    // still in flight and settles on its terminal status on the clock. Neither status is one
    // a hybrid directory can be created from, and the sentence names the status the stored
    // record is actually in.
    let case = "an assessment that has not succeeded";
    let started = ds(
        &router,
        "StartADAssessment",
        json!({
            "AssessmentConfiguration": {
                "DnsName": "selfmanaged.example.com",
                "CustomerDnsIps": ["10.24.34.100", "10.24.34.200"],
                "InstanceIds": ["i-10243410", "i-10243420"],
                "VpcSettings": {
                    "VpcId": "vpc-0a1b2c3d",
                    "SubnetIds": ["subnet-0a1b2c3d", "subnet-1a2b3c4d"]
                }
            }
        }),
        case,
    )
    .await;
    let assessment_id = text(&started, "AssessmentId", case);
    let answered = create_hybrid_ad(&router, &secret_arn, &assessment_id, None).await;
    let (status, code, message, parsed) = &answered;
    assert_eq!(
        (*status, code.as_str()),
        (400, "ClientException"),
        "case {case:?}: expected the unsuccessful-assessment class, got {status} {code} with \
         {parsed}"
    );
    let reported_status = message
        .split("is in status ")
        .nth(1)
        .and_then(|tail| tail.split('.').next())
        .unwrap_or_default()
        .to_string();
    assert!(
        ["IN_PROGRESS", "FAILED"].contains(&reported_status.as_str()),
        "case {case:?}: expected the stored status in the sentence, got {message:?}"
    );
    assert_eq!(
        message,
        &format!(
            "Directory assessment {assessment_id} is in status {reported_status}. You must \
             have a successful directory assessment before you create a hybrid directory."
        ),
        "case {case:?}: expected the unsuccessful-assessment sentence, got {message:?}"
    );

    // Once the clock has settled the run, the same call is still refused — and names the
    // settled status this time.
    let case = "an assessment whose run has settled";
    let settled = poll_until(case, "the assessment run to settle", || async {
        let described = ds(
            &router,
            "DescribeADAssessment",
            json!({ "AssessmentId": assessment_id }),
            case,
        )
        .await;
        described["Assessment"]["Status"]
            .as_str()
            .unwrap_or_default()
            .to_string()
    }, |status: &String| status != "IN_PROGRESS")
    .await;
    let answered = create_hybrid_ad(&router, &secret_arn, &assessment_id, None).await;
    let (_, _, message, _) = &answered;
    assert_eq!(
        message,
        &format!(
            "Directory assessment {assessment_id} is in status {settled}. You must have a \
             successful directory assessment before you create a hybrid directory."
        ),
        "case {case:?}: expected the settled status in the sentence, got {message:?}"
    );

    // Nothing was created by any of the refusals above.
    let described = ds(&router, "DescribeDirectories", json!({}), case).await;
    let held = described["DirectoryDescriptions"]
        .as_array()
        .map(Vec::len)
        .unwrap_or_default();
    assert_eq!(
        held, 0,
        "case {case:?}: expected a refused create to leave no directory, got {described}"
    );
}

/// One row of the served-create table: the environment the assessment validated, and the
/// tags the create is called with.
struct ServedCase {
    case: &'static str,
    dns_name: &'static str,
    dns_ips: Vec<&'static str>,
    instance_ids: Vec<&'static str>,
    vpc_id: &'static str,
    subnet_ids: Vec<&'static str>,
    tags: Option<Value>,
}

/// Seed a SUCCESSFUL assessment of `row`'s environment in the Directory Service store and
/// answer its id.
///
/// Seeded rather than started through `StartADAssessment`, because an assessment "checks
/// compatibility and connectivity of the self-managed AD environment" and this emulator
/// reaches no such environment, so no operation of it brings a run to `SUCCESS` — the status
/// `CreateHybridAD` requires. The record is the one that operation persists, written through
/// the service's own store and its own id minting, and every assertion below is read back
/// over the wire.
fn successful_assessment(engine: &engine::InMemoryEngine, row: &ServedCase) -> String {
    let state = ds_state::service_state(engine).expect("the Directory Service store");
    let mut store = state.lock();
    let assessment_id = store.mint_assessment_id();
    let seq = store.next_seq();
    let now = SystemTime::now();
    store.assessments.insert(
        assessment_id.clone(),
        ds_state::AssessmentRecord {
            assessment_id: assessment_id.clone(),
            directory_id: None,
            dns_name: Some(row.dns_name.to_string()),
            customer_dns_ips: row.dns_ips.iter().map(|ip| (*ip).to_string()).collect(),
            vpc_id: Some(row.vpc_id.to_string()),
            subnet_ids: row
                .subnet_ids
                .iter()
                .map(|subnet| (*subnet).to_string())
                .collect(),
            security_group_ids: Vec::new(),
            self_managed_instance_ids: row
                .instance_ids
                .iter()
                .map(|instance| (*instance).to_string())
                .collect(),
            report_type: "CUSTOMER".to_string(),
            status: ds_state::ASSESSMENT_STATUS_SUCCESS.to_string(),
            status_reason: None,
            start_time: now,
            last_update: now,
            status_due_at: None,
            seq,
        },
    );
    assessment_id
}

#[tokio::test]
async fn a_served_create_reports_the_environment_its_assessment_validated() {
    let rows = vec![
        ServedCase {
            case: "a two-node environment with tags",
            dns_name: "corp.example.com",
            dns_ips: vec!["10.24.34.100", "10.24.34.200"],
            instance_ids: vec!["i-10243410", "i-10243420"],
            vpc_id: "vpc-0a1b2c3d",
            subnet_ids: vec!["subnet-0a1b2c3d", "subnet-1a2b3c4d"],
            tags: Some(json!([
                { "Key": "env", "Value": "prod" },
                { "Key": "team", "Value": "identity" }
            ])),
        },
        ServedCase {
            case: "another environment, no tags, seventeen-digit node ids",
            dns_name: "hybrid.directory.example.org",
            dns_ips: vec!["192.168.10.5", "192.168.11.5"],
            instance_ids: vec!["mi-0123456789abcdef0", "i-0f1e2d3c4b5a69788"],
            vpc_id: "vpc-00000000000000001",
            subnet_ids: vec!["subnet-00000000000000001", "subnet-00000000000000002"],
            tags: None,
        },
    ];
    for row in rows {
        let case = row.case;
        let (router, engine) = emulator();
        let secret_arn = create_secret(
            &router,
            &format!("hybrid-served-{}", row.dns_name.replace('.', "-")),
            &good_document(),
            case,
        )
        .await;
        let assessment_id = successful_assessment(&engine, &row);

        let (status, code, message, answer) =
            create_hybrid_ad(&router, &secret_arn, &assessment_id, row.tags.clone()).await;
        assert_eq!(
            (status, code.as_str(), message.as_str()),
            (200, "", ""),
            "case {case:?}: expected the create to be served, got {answer}"
        );
        let directory_id = text(&answer, "DirectoryId", case);
        let suffix = directory_id.strip_prefix("d-").unwrap_or_default();
        assert!(
            suffix.len() == 10
                && suffix
                    .bytes()
                    .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase()),
            "case {case:?}: expected a DirectoryId matching ^d-[0-9a-f]{{10}}$, got \
             {directory_id:?}"
        );

        // READ BACK over the wire: the directory the create persisted, and the self-managed
        // side it read off the assessment.
        let described = ds(
            &router,
            "DescribeDirectories",
            json!({ "DirectoryIds": [directory_id] }),
            case,
        )
        .await;
        let directory = described["DirectoryDescriptions"][0].clone();
        assert_eq!(
            directory["Name"],
            json!(row.dns_name),
            "case {case:?}: expected the assessed domain as the directory's name, got \
             {directory}"
        );
        assert_eq!(
            directory["Type"],
            json!("MicrosoftAD"),
            "case {case:?}: expected a Managed Microsoft AD directory, got {directory}"
        );
        assert_eq!(
            directory["Edition"],
            json!("Hybrid"),
            "case {case:?}: expected the hybrid edition, got {directory}"
        );
        assert_eq!(
            directory["HybridSettings"]["SelfManagedDnsIpAddrs"],
            json!(row.dns_ips),
            "case {case:?}: expected the assessed self-managed DNS servers, got {directory}"
        );
        assert_eq!(
            directory["HybridSettings"]["SelfManagedInstanceIds"],
            json!(row.instance_ids),
            "case {case:?}: expected the assessed managed nodes, got {directory}"
        );
        assert_eq!(
            directory["VpcSettings"]["VpcId"],
            json!(row.vpc_id),
            "case {case:?}: expected the assessed VPC, got {directory}"
        );
        assert_eq!(
            directory["VpcSettings"]["SubnetIds"],
            json!(row.subnet_ids),
            "case {case:?}: expected the assessed subnets, got {directory}"
        );

        // The tags the create was called with, read back through the tag listing.
        let listed = ds(
            &router,
            "ListTagsForResource",
            json!({ "ResourceId": directory_id }),
            case,
        )
        .await;
        let mut reported: Vec<(String, String)> = listed["Tags"]
            .as_array()
            .unwrap_or(&Vec::new())
            .iter()
            .map(|tag| {
                (
                    tag["Key"].as_str().unwrap_or_default().to_string(),
                    tag["Value"].as_str().unwrap_or_default().to_string(),
                )
            })
            .collect();
        reported.sort();
        let mut asked: Vec<(String, String)> = row
            .tags
            .clone()
            .and_then(|tags| tags.as_array().cloned())
            .unwrap_or_default()
            .iter()
            .map(|tag| {
                (
                    tag["Key"].as_str().unwrap_or_default().to_string(),
                    tag["Value"].as_str().unwrap_or_default().to_string(),
                )
            })
            .collect();
        asked.sort();
        assert_eq!(
            reported, asked,
            "case {case:?}: expected the tags the create was called with, got {listed}"
        );

        // "A directory assessment is automatically created when you create a hybrid
        // directory" — the SYSTEM one, for the directory this create made.
        let assessments = ds(&router, "ListADAssessments", json!({}), case).await;
        let system: Vec<Value> = assessments["Assessments"]
            .as_array()
            .unwrap_or(&Vec::new())
            .iter()
            .filter(|summary| summary["ReportType"] == json!("SYSTEM"))
            .cloned()
            .collect();
        assert_eq!(
            system.len(),
            1,
            "case {case:?}: expected one system-initiated assessment for the create, got \
             {assessments}"
        );
        assert_eq!(
            system[0]["DirectoryId"],
            json!(directory_id),
            "case {case:?}: expected the system assessment to name the created directory, got \
             {assessments}"
        );

        // The build the create started brings the directory into service on the clock, which
        // is the condition a client's waiter polls for.
        let stage = poll_until(case, "the directory to report itself in service", || async {
            let described = ds(
                &router,
                "DescribeDirectories",
                json!({ "DirectoryIds": [directory_id] }),
                case,
            )
            .await;
            described["DirectoryDescriptions"][0]["Stage"]
                .as_str()
                .unwrap_or_default()
                .to_string()
        }, |stage: &String| stage == "Active")
        .await;
        assert_eq!(
            stage, "Active",
            "case {case:?}: expected the directory in service, got {stage:?}"
        );
    }
}

/// Poll `probe` until the value it answers satisfies `settled`, and answer that value — or
/// fail naming the case, what was waited for and the last value observed.
///
/// The CONDITION is what every wait here is bounded by rather than a span of time, so no row
/// depends on how fast the host runs.
async fn poll_until<T, P, F>(
    case: &str,
    awaited: &str,
    probe: P,
    settled: impl Fn(&T) -> bool,
) -> T
where
    T: std::fmt::Debug,
    P: Fn() -> F,
    F: std::future::Future<Output = T>,
{
    let started = Instant::now();
    loop {
        let observed = probe().await;
        if settled(&observed) {
            return observed;
        }
        assert!(
            started.elapsed() < POLL_DEADLINE,
            "case {case:?}: expected {awaited} within {POLL_DEADLINE:?}, last observed \
             {observed:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}
