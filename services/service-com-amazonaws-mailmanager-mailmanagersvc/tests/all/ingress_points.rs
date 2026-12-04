// SPDX-License-Identifier: CC0-1.0

//! The ingress-endpoint lifecycle (`CreateIngressPoint`, `GetIngressPoint`), end to end over
//! the wire.
//!
//! Every assertion here goes through the real request path — `MultiServiceRouter::dispatch`
//! with `awsJson1_0` bodies, `POST /` and `X-Amz-Target: MailManagerSvc.<Operation>` — so
//! what it pins is the emulator's HTTP behaviour, not an internal helper.
//!
//! The tests are tables: each row is one input drawn from the class the rule covers (every
//! `IngressPointType`, every `IngressPointConfiguration` variant, both `NetworkConfiguration`
//! variants and every `IpType`, the `TlsPolicy` values, several name shapes across the
//! modelled pattern and both length bounds, several tag sets, the regional `FIPS` rule, the
//! attachment of a rule set and a traffic policy, the idempotency contract and the
//! ingress-endpoint quota).
//!
//! Nothing here waits for a fixed time: where the status a created endpoint is owed matters,
//! the CONDITION is polled for, and the two sides of the transition are also pinned on records
//! whose due instant is placed in the store.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use service_com_amazonaws_mailmanager_mailmanagersvc::state::{
    self, INGRESS_POINT_PROVISIONING_MILLIS, INGRESS_POINT_STATUS_ACTIVE,
    INGRESS_POINT_STATUS_PROVISIONING, MAX_INGRESS_POINTS,
};
use service_com_amazonaws_mailmanager_mailmanagersvc::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The region the tests sign for unless they name another; the ARNs the service returns must
/// carry it.
const REGION: &str = "eu-west-1";

/// The account id every emulated ARN carries (`engine::EMULATOR_ACCOUNT_ID`).
const ACCOUNT: &str = engine::EMULATOR_ACCOUNT_ID;

/// How long the suite waits for a created endpoint's `ACTIVE` status to fall due before
/// giving up. Generously past [`INGRESS_POINT_PROVISIONING_MILLIS`], since what is waited for
/// is a CONDITION (the endpoint reports `ACTIVE`) and not a duration: a loaded host may take
/// much longer than the span to get round to the next call.
const ACTIVE_DEADLINE: Duration = Duration::from_secs(60);

/// How often the suite looks again while waiting for that condition.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// A Secrets Manager secret ARN inside `SecretArn`'s modelled pattern
/// (`smithy_query(query="shape",shape="SecretArn")`).
const SECRET_ARN: &str = "arn:aws:secretsmanager:eu-west-1:123456789012:secret:mail-smtp-aBcDeF";

/// An SMTP password inside `SmtpPassword`'s modelled 8..64 length and pattern.
const SMTP_PASSWORD: &str = "Str0ng!Passw0rd-42";

/// One emulator holding one MailManager service on one shared engine.
struct Harness {
    router: MultiServiceRouter,
    engine: Arc<engine::InMemoryEngine>,
}

impl Harness {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        // The signature itself is not under test here, and the fixed test credential
        // below is not this process's signing key.
        router.set_request_authentication(false);
        router.register_service(EmulatedService::new(Arc::clone(&engine)));
        Self { router, engine }
    }

    /// Call one operation signed for [`REGION`] and return `(http status, parsed body)`.
    async fn call(&self, operation: &str, body: Value) -> (u16, Value) {
        self.call_in_region(REGION, operation, body).await
    }

    /// Call one operation signed for `region` and return `(http status, parsed body)`.
    async fn call_in_region(&self, region: &str, operation: &str, body: Value) -> (u16, Value) {
        let request = http::Request::builder()
            .method("POST")
            .uri("/")
            .header("content-type", "application/x-amz-json-1.0")
            .header("x-amz-target", format!("MailManagerSvc.{operation}"))
            // A signed SDK request routes by its SigV4 credential scope, whose 4th field
            // is this service's signing name (`ses`) and whose 3rd is the region the
            // response's ARNs must use.
            .header(
                "authorization",
                format!(
                    "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20261021/{region}/ses/aws4_request, \
                     SignedHeaders=host;x-amz-target, Signature=0000"
                ),
            )
            .body(bytes::Bytes::from(
                serde_json::to_vec(&body).expect("the request body serializes"),
            ))
            .expect("a valid HTTP request");

        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let parsed = if response.body().is_empty() {
            json!({})
        } else {
            serde_json::from_slice(response.body()).unwrap_or(Value::Null)
        };
        (status, parsed)
    }

    /// Create the rule set and traffic policy an ingress endpoint attaches to, and return
    /// their ids.
    async fn attachments(&self, suffix: &str) -> (String, String) {
        let (status, out) = self
            .call(
                "CreateRuleSet",
                json!({ "RuleSetName": format!("rules-{suffix}"), "Rules": [] }),
            )
            .await;
        assert_eq!(
            status, 200,
            "CreateRuleSet must answer 200, got {status} {out:?}"
        );
        let rule_set_id = out["RuleSetId"]
            .as_str()
            .unwrap_or_else(|| panic!("CreateRuleSet returned no RuleSetId: {out:?}"))
            .to_string();

        let (status, out) = self
            .call(
                "CreateTrafficPolicy",
                json!({
                    "TrafficPolicyName": format!("policy-{suffix}"),
                    "PolicyStatements": [],
                    "DefaultAction": "ALLOW",
                }),
            )
            .await;
        assert_eq!(
            status, 200,
            "CreateTrafficPolicy must answer 200, got {status} {out:?}"
        );
        let traffic_policy_id = out["TrafficPolicyId"]
            .as_str()
            .unwrap_or_else(|| panic!("CreateTrafficPolicy returned no TrafficPolicyId: {out:?}"))
            .to_string();

        (rule_set_id, traffic_policy_id)
    }

    /// Create an ingress endpoint and return its `IngressPointId`, failing the test on any
    /// refusal.
    async fn create(&self, body: Value) -> String {
        let (status, out) = self.call("CreateIngressPoint", body.clone()).await;
        assert_eq!(
            status, 200,
            "case {body:?}: expected CreateIngressPoint to answer 200, got {status} {out:?}"
        );
        out["IngressPointId"]
            .as_str()
            .unwrap_or_else(|| {
                panic!("case {body:?}: CreateIngressPoint returned no IngressPointId: {out:?}")
            })
            .to_string()
    }

    /// `GetIngressPoint` on `ingress_point_id`, which must answer 200.
    async fn get(&self, case: &str, body: Value) -> Value {
        let (status, out) = self.call("GetIngressPoint", body).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected GetIngressPoint to answer 200, got {status} {out:?}"
        );
        out
    }

    /// How many ingress endpoints this service's store holds.
    fn stored_ingress_points(&self) -> usize {
        let store = state::service_state(&*self.engine).expect("this service's store");
        let held = store.lock().ingress_points.len();
        held
    }

    /// Place the instant `ingress_point_id`'s `ACTIVE` status falls due, so both sides of the
    /// transition can be read without waiting for either.
    fn set_active_at(&self, ingress_point_id: &str, active_at_millis: i64) {
        let store = state::service_state(&*self.engine).expect("this service's store");
        let mut store = store.lock();
        let record = store
            .ingress_points
            .get_mut(ingress_point_id)
            .unwrap_or_else(|| panic!("the store holds ingress point {ingress_point_id}"));
        record.active_at_millis = active_at_millis;
    }
}

/// The wire error code of a failure body: the `__type` member, without its namespace.
fn error_code(body: &Value) -> String {
    body.get("__type")
        .and_then(Value::as_str)
        .unwrap_or("<no __type>")
        .split('#')
        .next_back()
        .unwrap_or_default()
        .to_string()
}

/// The `Message` of a failure body.
fn error_message(body: &Value) -> String {
    body.get("Message")
        .or_else(|| body.get("message"))
        .and_then(Value::as_str)
        .unwrap_or("<no Message>")
        .to_string()
}

/// A minted `IngressPointId` satisfies `IngressPointId`'s modelled constraint: length 1..100
/// (`smithy_query(query="shape",shape="IngressPointId")` declares no pattern).
fn assert_well_formed_id(case: &str, id: &str) {
    assert!(
        (1..=100).contains(&id.len()),
        "case {case:?}: IngressPointId must be 1..100 characters, got {id:?} of {} characters",
        id.len()
    );
}

/// A mutual-TLS configuration carrying a trust store, as `TlsAuthConfiguration` declares one
/// (`smithy_query(query="shape",shape="TrustStore")`: `CAContent` required, `CrlContent` and
/// `KmsKeyArn` optional).
fn trust_store_configuration(with_crl: bool) -> Value {
    let mut trust_store = json!({
        "CAContent": "-----BEGIN CERTIFICATE-----\nTEST-CA\n-----END CERTIFICATE-----\n",
    });
    if with_crl {
        trust_store["CrlContent"] =
            json!("-----BEGIN X509 CRL-----\nTEST-CRL\n-----END X509 CRL-----\n");
        trust_store["KmsKeyArn"] =
            json!("arn:aws:kms:eu-west-1:123456789012:key/11111111-2222-3333-4444-555555555555");
    }
    json!({ "TlsAuthConfiguration": { "TrustStore": trust_store } })
}

/// The `IngressPointAuthConfiguration` a read must report for an endpoint created with
/// `configuration`, with the trust store contents included or not.
///
/// The password itself is never part of it: `SmtpPassword` is `@sensitive` and the only thing
/// the model reports about it is the VERSION it is recorded under
/// (`IngressPointPasswordConfiguration$SmtpPasswordVersion`), which is `v1` for a password
/// nothing has rotated.
fn expected_auth_configuration(configuration: &Value, include_trust_store: bool) -> Value {
    if configuration.is_null() {
        return Value::Null;
    }
    if configuration.get("SmtpPassword").is_some() {
        return json!({ "IngressPointPasswordConfiguration": { "SmtpPasswordVersion": "v1" } });
    }
    if let Some(secret_arn) = configuration.get("SecretArn") {
        return json!({ "SecretArn": secret_arn });
    }
    let tls = configuration
        .get("TlsAuthConfiguration")
        .cloned()
        .unwrap_or_else(|| panic!("an IngressPointConfiguration variant: {configuration:?}"));
    if include_trust_store {
        json!({ "TlsAuthConfiguration": tls })
    } else {
        json!({ "TlsAuthConfiguration": {} })
    }
}

/// One row of the round-trip table: a create request and what a read of what it created must
/// report.
struct Row {
    case: &'static str,
    name: String,
    point_type: &'static str,
    /// The `IngressPointConfiguration`, or `Value::Null` for a create that names none.
    configuration: Value,
    /// The `NetworkConfiguration`, or `Value::Null` for a create that names none.
    network: Value,
    /// The `TlsPolicy`, or `Value::Null` for a create that names none.
    tls_policy: Value,
    /// The `Tags`, or `Value::Null` for a create that names none.
    tags: Value,
}

/// The rows the round-trip table spans: every `IngressPointType`, every
/// `IngressPointConfiguration` variant, both `NetworkConfiguration` variants with each
/// `IpType`, the `TlsPolicy` values valid in every region, several `IngressPointName` shapes
/// across the modelled pattern (`^[A-Za-z0-9_\-]+$`) and both ends of its 3..63 length, and
/// several tag sets.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "an OPEN endpoint with nothing but the required members",
            name: "abc".to_string(),
            point_type: "OPEN",
            configuration: Value::Null,
            network: Value::Null,
            tls_policy: Value::Null,
            tags: Value::Null,
        },
        Row {
            case: "an OPEN endpoint on an explicit IPv4 public network, TLS required",
            name: "with_underscore".to_string(),
            point_type: "OPEN",
            configuration: Value::Null,
            network: json!({ "PublicNetworkConfiguration": { "IpType": "IPV4" } }),
            tls_policy: json!("REQUIRED"),
            tags: json!([{ "Key": "team", "Value": "mail" }]),
        },
        Row {
            case: "an OPEN endpoint on a dual-stack public network, TLS optional",
            name: "with-hyphens-too".to_string(),
            point_type: "OPEN",
            configuration: Value::Null,
            network: json!({ "PublicNetworkConfiguration": { "IpType": "DUAL_STACK" } }),
            tls_policy: json!("OPTIONAL"),
            tags: json!([
                { "Key": "team", "Value": "mail" },
                { "Key": "env", "Value": "test" },
                { "Key": "empty-value", "Value": "" },
            ]),
        },
        Row {
            case: "an AUTH endpoint behind an SMTP password, on a private network",
            name: "0123456789".to_string(),
            point_type: "AUTH",
            configuration: json!({ "SmtpPassword": SMTP_PASSWORD }),
            network: json!({
                "PrivateNetworkConfiguration": { "VpcEndpointId": "vpce-0123456789abcdef0" },
            }),
            tls_policy: Value::Null,
            tags: Value::Null,
        },
        Row {
            case: "an AUTH endpoint behind a Secrets Manager secret",
            name: "MiXeD_Case-9".to_string(),
            point_type: "AUTH",
            configuration: json!({ "SecretArn": SECRET_ARN }),
            network: Value::Null,
            tls_policy: json!("REQUIRED"),
            tags: json!([{ "Key": "team", "Value": "mail" }]),
        },
        Row {
            case: "an MTLS endpoint with a CA-only trust store",
            name: "x".repeat(63),
            point_type: "MTLS",
            configuration: trust_store_configuration(false),
            network: json!({ "PublicNetworkConfiguration": { "IpType": "DUAL_STACK" } }),
            tls_policy: json!("OPTIONAL"),
            tags: Value::Null,
        },
        Row {
            case: "an MTLS endpoint with a trust store carrying a CRL and a KMS key",
            name: "mtls-with-crl".to_string(),
            point_type: "MTLS",
            configuration: trust_store_configuration(true),
            network: Value::Null,
            tls_policy: json!("REQUIRED"),
            tags: json!([{ "Key": "env", "Value": "test" }]),
        },
    ]
}

/// The create request body of one row.
fn create_body(row: &Row, rule_set_id: &str, traffic_policy_id: &str) -> Value {
    let mut body = json!({
        "IngressPointName": row.name,
        "Type": row.point_type,
        "RuleSetId": rule_set_id,
        "TrafficPolicyId": traffic_policy_id,
    });
    for (member, value) in [
        ("IngressPointConfiguration", &row.configuration),
        ("NetworkConfiguration", &row.network),
        ("TlsPolicy", &row.tls_policy),
        ("Tags", &row.tags),
    ] {
        if !value.is_null() {
            body[member] = value.clone();
        }
    }
    body
}

/// What `CreateIngressPoint` stores is what `GetIngressPoint` reports: every member of the
/// created endpoint, over the whole class of create requests the model admits.
#[tokio::test]
async fn create_then_get_round_trips_every_member_of_an_ingress_point() {
    let harness = Harness::new();
    let (rule_set_id, traffic_policy_id) = harness.attachments("round-trip").await;

    let rows = rows();
    let mut minted: Vec<String> = Vec::new();
    for row in &rows {
        let case = row.case;
        let body = create_body(row, &rule_set_id, &traffic_policy_id);

        let ingress_point_id = harness.create(body.clone()).await;
        assert_well_formed_id(case, &ingress_point_id);
        minted.push(ingress_point_id.clone());

        let out = harness
            .get(case, json!({ "IngressPointId": ingress_point_id }))
            .await;

        assert_eq!(
            out["IngressPointId"].as_str(),
            Some(ingress_point_id.as_str()),
            "case {case:?}: GetIngressPoint must report the id the create minted, got {out:?}"
        );
        assert_eq!(
            out["IngressPointName"].as_str(),
            Some(row.name.as_str()),
            "case {case:?}: the stored name must be reported verbatim, got {out:?}"
        );
        assert_eq!(
            out["IngressPointArn"].as_str(),
            Some(
                format!("arn:aws:ses:{REGION}:{ACCOUNT}:mailmanager-ingress-point/{ingress_point_id}")
                    .as_str()
            ),
            "case {case:?}: unexpected IngressPointArn, got {out:?}"
        );
        assert_eq!(
            out["Type"].as_str(),
            Some(row.point_type),
            "case {case:?}: the stored type must be reported, got {out:?}"
        );
        assert_eq!(
            out["RuleSetId"].as_str(),
            Some(rule_set_id.as_str()),
            "case {case:?}: the attached rule set must be reported, got {out:?}"
        );
        assert_eq!(
            out["TrafficPolicyId"].as_str(),
            Some(traffic_policy_id.as_str()),
            "case {case:?}: the attached traffic policy must be reported, got {out:?}"
        );

        // `TlsPolicy` has no modelled `@default`, and an endpoint created without one answers
        // under the policy that refuses nothing.
        let expected_tls_policy = row
            .tls_policy
            .as_str()
            .unwrap_or(state::DEFAULT_TLS_POLICY);
        assert_eq!(
            out["TlsPolicy"].as_str(),
            Some(expected_tls_policy),
            "case {case:?}: expected TlsPolicy {expected_tls_policy:?}, got {out:?}"
        );

        // "If not specified, the default network type is IPv4-only"
        // (`CreateIngressPointRequest$NetworkConfiguration`).
        let expected_network = if row.network.is_null() {
            json!({ "PublicNetworkConfiguration": { "IpType": "IPV4" } })
        } else {
            row.network.clone()
        };
        assert_eq!(
            out["NetworkConfiguration"], expected_network,
            "case {case:?}: expected NetworkConfiguration {expected_network:?}, got {out:?}"
        );

        let expected_auth = expected_auth_configuration(&row.configuration, false);
        if expected_auth.is_null() {
            assert!(
                out.get("IngressPointAuthConfiguration").is_none(),
                "case {case:?}: an endpoint that authenticates nobody must report no \
                 IngressPointAuthConfiguration, got {out:?}"
            );
        } else {
            assert_eq!(
                out["IngressPointAuthConfiguration"], expected_auth,
                "case {case:?}: expected IngressPointAuthConfiguration {expected_auth:?}, got \
                 {out:?}"
            );
        }

        // The submitted SMTP password is `@sensitive` and no member reports it, so it must
        // appear nowhere in the answer.
        let rendered = out.to_string();
        assert!(
            !rendered.contains(SMTP_PASSWORD),
            "case {case:?}: the submitted SMTP password must not be reported, got {out:?}"
        );

        let created = out["CreatedTimestamp"].as_f64().unwrap_or_else(|| {
            panic!("case {case:?}: GetIngressPoint must report a CreatedTimestamp, got {out:?}")
        });
        let updated = out["LastUpdatedTimestamp"].as_f64().unwrap_or_else(|| {
            panic!("case {case:?}: GetIngressPoint must report a LastUpdatedTimestamp, got {out:?}")
        });
        assert!(
            created > 0.0,
            "case {case:?}: CreatedTimestamp must be an instant, got {created}"
        );
        assert_eq!(
            created, updated,
            "case {case:?}: an endpoint nothing has updated reports its creation instant as its \
             LastUpdatedTimestamp, got {created} and {updated}"
        );

        // `ARecord` is the address of the SMTP socket this endpoint receives mail on, published
        // from the instant the endpoint is `ACTIVE` — the state in which a caller is expected to
        // point an MX record at it. An endpoint still `PROVISIONING` publishes none. The address
        // itself is exercised by the ingress-delivery suite.
        let publishes_an_address = out
            .get("ARecord")
            .and_then(Value::as_str)
            .is_some_and(|a_record| !a_record.is_empty());
        let active = out["Status"].as_str() == Some(INGRESS_POINT_STATUS_ACTIVE);
        assert_eq!(
            publishes_an_address, active,
            "case {case:?}: an ACTIVE endpoint publishes its ARecord and one that is still \
             provisioning publishes none, got {out:?}"
        );

        // A second read answers the same thing: the read changed nothing.
        let again = harness
            .get(case, json!({ "IngressPointId": ingress_point_id }))
            .await;
        assert_eq!(
            again["IngressPointId"], out["IngressPointId"],
            "case {case:?}: two reads of one endpoint must report one endpoint, got {again:?}"
        );
        assert_eq!(
            again["Status"], out["Status"],
            "case {case:?}: a read must not move the status, got {again:?}"
        );
    }

    minted.sort();
    let distinct = {
        let mut ids = minted.clone();
        ids.dedup();
        ids.len()
    };
    assert_eq!(
        distinct,
        rows.len(),
        "every create must mint its own IngressPointId, got {minted:?}"
    );
}

/// A mutual-TLS endpoint's trust store contents travel only with a read that asks for them:
/// "Use INCLUDE to retrieve trust store certificate and CRL contents"
/// (`GetIngressPointRequest$IncludeTrustStoreContents`).
#[tokio::test]
async fn the_trust_store_contents_are_reported_only_when_the_read_asks_for_them() {
    let harness = Harness::new();
    let (rule_set_id, traffic_policy_id) = harness.attachments("trust-store").await;

    // Rows: a CA-only trust store and one carrying a CRL and a KMS key, each read without the
    // option, with EXCLUDE and with INCLUDE.
    for with_crl in [false, true] {
        let configuration = trust_store_configuration(with_crl);
        let ingress_point_id = harness
            .create(json!({
                "IngressPointName": format!("mtls-{with_crl}"),
                "Type": "MTLS",
                "RuleSetId": rule_set_id,
                "TrafficPolicyId": traffic_policy_id,
                "IngressPointConfiguration": configuration,
            }))
            .await;

        for option in [Value::Null, json!("EXCLUDE"), json!("INCLUDE")] {
            let case = format!("a trust store with a CRL: {with_crl}, read with {option:?}");
            let mut body = json!({ "IngressPointId": ingress_point_id });
            if !option.is_null() {
                body["IncludeTrustStoreContents"] = option.clone();
            }
            let out = harness.get(&case, body).await;
            let expected =
                expected_auth_configuration(&configuration, option.as_str() == Some("INCLUDE"));
            assert_eq!(
                out["IngressPointAuthConfiguration"], expected,
                "case {case:?}: expected IngressPointAuthConfiguration {expected:?}, got {out:?}"
            );
        }
    }
}

/// A created ingress endpoint is not ready at the instant it is created: it reports
/// `PROVISIONING` until the status the create owes it falls due, and `ACTIVE` from then on.
///
/// Both sides are read on records whose due instant is placed in the store, so neither
/// assertion depends on how fast the host runs; the span the create itself attaches is checked
/// against [`INGRESS_POINT_PROVISIONING_MILLIS`] too.
#[tokio::test]
async fn an_ingress_point_provisions_before_it_is_active() {
    let harness = Harness::new();
    let (rule_set_id, traffic_policy_id) = harness.attachments("status").await;

    let ingress_point_id = harness
        .create(json!({
            "IngressPointName": "status-endpoint",
            "Type": "OPEN",
            "RuleSetId": rule_set_id,
            "TrafficPolicyId": traffic_policy_id,
        }))
        .await;

    // The create attaches the span itself: the endpoint's `ACTIVE` status falls due that long
    // after the instant it was created.
    {
        let store = state::service_state(&*harness.engine).expect("this service's store");
        let store = store.lock();
        let record = &store.ingress_points[&ingress_point_id];
        assert_eq!(
            record.active_at_millis - record.created_at_millis,
            INGRESS_POINT_PROVISIONING_MILLIS,
            "the create must make ACTIVE fall due {INGRESS_POINT_PROVISIONING_MILLIS}ms after \
             it, got {} and {}",
            record.created_at_millis,
            record.active_at_millis
        );
    }

    // Rows: a due instant far in the future, one exactly now, and one already past.
    let now = state::now_millis();
    let cases: [(&str, i64, &str); 3] = [
        ("still provisioning", now + 3_600_000, INGRESS_POINT_STATUS_PROVISIONING),
        ("just fallen due", now, INGRESS_POINT_STATUS_ACTIVE),
        ("long since due", now - 3_600_000, INGRESS_POINT_STATUS_ACTIVE),
    ];
    for (case, active_at_millis, expected) in cases {
        harness.set_active_at(&ingress_point_id, active_at_millis);
        let out = harness
            .get(case, json!({ "IngressPointId": ingress_point_id }))
            .await;
        assert_eq!(
            out["Status"].as_str(),
            Some(expected),
            "case {case:?}: expected Status {expected:?}, got {out:?}"
        );
    }

    // And with nothing placed in the store, a created endpoint reaches `ACTIVE` on its own:
    // the CONDITION is looked for again until it holds.
    let second = harness
        .create(json!({
            "IngressPointName": "status-endpoint-two",
            "Type": "OPEN",
            "RuleSetId": rule_set_id,
            "TrafficPolicyId": traffic_policy_id,
        }))
        .await;
    let deadline = Instant::now() + ACTIVE_DEADLINE;
    loop {
        let out = harness
            .get("provisioning on its own", json!({ "IngressPointId": second }))
            .await;
        let status = out["Status"].as_str().unwrap_or("<no Status>").to_string();
        if status == INGRESS_POINT_STATUS_ACTIVE {
            break;
        }
        assert_eq!(
            status, INGRESS_POINT_STATUS_PROVISIONING,
            "an endpoint reaches ACTIVE through PROVISIONING and no other status, got {out:?}"
        );
        assert!(
            Instant::now() < deadline,
            "the endpoint never reported ACTIVE, last read {out:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// An ingress endpoint attaches an EXISTING rule set and traffic policy: a create naming one
/// this store does not hold is refused with the modelled `ValidationException` and persists
/// nothing.
#[tokio::test]
async fn an_ingress_point_attaches_only_a_rule_set_and_traffic_policy_that_exist() {
    let harness = Harness::new();
    let (rule_set_id, traffic_policy_id) = harness.attachments("attachments").await;

    // A rule set and a traffic policy that existed and were then deleted, so the refusal is
    // not only about ids this store never minted.
    let (deleted_rule_set, deleted_traffic_policy) = harness.attachments("deleted").await;
    let (status, out) = harness
        .call("DeleteRuleSet", json!({ "RuleSetId": deleted_rule_set }))
        .await;
    assert_eq!(
        status, 200,
        "DeleteRuleSet must answer 200, got {status} {out:?}"
    );
    let (status, out) = harness
        .call(
            "DeleteTrafficPolicy",
            json!({ "TrafficPolicyId": deleted_traffic_policy }),
        )
        .await;
    assert_eq!(
        status, 200,
        "DeleteTrafficPolicy must answer 200, got {status} {out:?}"
    );

    // Rows: an id of no resource at all, an id of a resource that has been deleted, and a
    // minted id with one character changed — on each of the two attachments.
    let mut tampered_rule_set = rule_set_id.clone();
    tampered_rule_set.replace_range(0..1, "z");
    let mut tampered_policy = traffic_policy_id.clone();
    tampered_policy.replace_range(0..1, "z");
    let cases: [(&str, String, String, String); 6] = [
        (
            "a rule set id nothing minted",
            "no-such-rule-set".to_string(),
            traffic_policy_id.clone(),
            state::rule_set_not_found_message("no-such-rule-set"),
        ),
        (
            "a minted rule set id with one character changed",
            tampered_rule_set.clone(),
            traffic_policy_id.clone(),
            state::rule_set_not_found_message(&tampered_rule_set),
        ),
        (
            "a deleted rule set",
            deleted_rule_set.clone(),
            traffic_policy_id.clone(),
            state::rule_set_not_found_message(&deleted_rule_set),
        ),
        (
            "a traffic policy id nothing minted",
            rule_set_id.clone(),
            "no-such-policy".to_string(),
            state::traffic_policy_not_found_message("no-such-policy"),
        ),
        (
            "a minted traffic policy id with one character changed",
            rule_set_id.clone(),
            tampered_policy.clone(),
            state::traffic_policy_not_found_message(&tampered_policy),
        ),
        (
            "a deleted traffic policy",
            rule_set_id.clone(),
            deleted_traffic_policy.clone(),
            state::traffic_policy_not_found_message(&deleted_traffic_policy),
        ),
    ];

    for (case, rules, policy, expected_message) in cases {
        let (status, out) = harness
            .call(
                "CreateIngressPoint",
                json!({
                    "IngressPointName": "attachment-check",
                    "Type": "OPEN",
                    "RuleSetId": rules,
                    "TrafficPolicyId": policy,
                }),
            )
            .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected a 400 refusal, got {status} {out:?}"
        );
        assert_eq!(
            error_code(&out),
            "ValidationException",
            "case {case:?}: unexpected error code, got {out:?}"
        );
        assert_eq!(
            error_message(&out),
            expected_message,
            "case {case:?}: unexpected message, got {out:?}"
        );
    }

    assert_eq!(
        harness.stored_ingress_points(),
        0,
        "a refused create must store nothing"
    );

    // The same request with both attachments in place is served.
    let created = harness
        .create(json!({
            "IngressPointName": "attachment-check",
            "Type": "OPEN",
            "RuleSetId": rule_set_id,
            "TrafficPolicyId": traffic_policy_id,
        }))
        .await;
    assert_well_formed_id("both attachments exist", &created);
}

/// "If you choose an Authenticated ingress endpoint, you must configure either an SMTP
/// password or a secret ARN" (`CreateIngressPointRequest$IngressPointConfiguration`): an `AUTH`
/// endpoint with neither is refused, and no other type needs one.
#[tokio::test]
async fn an_auth_ingress_point_needs_a_password_or_a_secret() {
    let harness = Harness::new();
    let (rule_set_id, traffic_policy_id) = harness.attachments("auth").await;

    let expected_message = "If you choose an Authenticated ingress endpoint, you must configure \
                            either an SMTP password or a secret ARN.";
    // Rows: `AUTH` with no configuration at all, and `AUTH` configured with mutual TLS, which
    // is neither of the two the documented requirement names.
    let refused: [(&str, Value); 2] = [
        ("AUTH with no configuration", Value::Null),
        (
            "AUTH configured with mutual TLS only",
            trust_store_configuration(false),
        ),
    ];
    for (case, configuration) in refused {
        let mut body = json!({
            "IngressPointName": "auth-endpoint",
            "Type": "AUTH",
            "RuleSetId": rule_set_id,
            "TrafficPolicyId": traffic_policy_id,
        });
        if !configuration.is_null() {
            body["IngressPointConfiguration"] = configuration;
        }
        let (status, out) = harness.call("CreateIngressPoint", body).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected a 400 refusal, got {status} {out:?}"
        );
        assert_eq!(
            error_code(&out),
            "ValidationException",
            "case {case:?}: unexpected error code, got {out:?}"
        );
        assert_eq!(
            error_message(&out),
            expected_message,
            "case {case:?}: unexpected message, got {out:?}"
        );
    }
    assert_eq!(
        harness.stored_ingress_points(),
        0,
        "a refused create must store nothing"
    );

    // Rows that are served: `AUTH` with either of the two configurations the requirement
    // names, and the other two types with no configuration at all.
    let served: [(&str, &str, Value); 4] = [
        (
            "AUTH with an SMTP password",
            "AUTH",
            json!({ "SmtpPassword": SMTP_PASSWORD }),
        ),
        (
            "AUTH with a secret ARN",
            "AUTH",
            json!({ "SecretArn": SECRET_ARN }),
        ),
        ("OPEN with no configuration", "OPEN", Value::Null),
        ("MTLS with no configuration", "MTLS", Value::Null),
    ];
    for (case, point_type, configuration) in served {
        let mut body = json!({
            "IngressPointName": "auth-endpoint",
            "Type": point_type,
            "RuleSetId": rule_set_id,
            "TrafficPolicyId": traffic_policy_id,
        });
        if !configuration.is_null() {
            body["IngressPointConfiguration"] = configuration;
        }
        let (status, out) = harness.call("CreateIngressPoint", body).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected CreateIngressPoint to answer 200, got {status} {out:?}"
        );
    }
}

/// "The FIPS value is only valid in US and Canada regions"
/// (`CreateIngressPointRequest$TlsPolicy`): a `FIPS` endpoint is created in a US or Canada
/// region and refused anywhere else, and no other `TlsPolicy` value is regional.
#[tokio::test]
async fn the_fips_tls_policy_is_only_served_in_us_and_canada_regions() {
    let harness = Harness::new();
    let (rule_set_id, traffic_policy_id) = harness.attachments("fips").await;

    // Rows: the US and Canada geographies across the partitions AWS writes them in, and
    // regions in three other geographies.
    let cases: [(&str, bool); 7] = [
        ("us-east-1", true),
        ("us-west-2", true),
        ("us-gov-west-1", true),
        ("ca-central-1", true),
        ("eu-west-1", false),
        ("ap-southeast-2", false),
        ("sa-east-1", false),
    ];
    for (region, served) in cases {
        for tls_policy in ["FIPS", "REQUIRED"] {
            let case = format!("{tls_policy} in {region}");
            let (status, out) = harness
                .call_in_region(
                    region,
                    "CreateIngressPoint",
                    json!({
                        "IngressPointName": "fips-endpoint",
                        "Type": "OPEN",
                        "RuleSetId": rule_set_id,
                        "TrafficPolicyId": traffic_policy_id,
                        "TlsPolicy": tls_policy,
                    }),
                )
                .await;
            // Only `FIPS` is regional: every other policy is served everywhere.
            if served || tls_policy != "FIPS" {
                assert_eq!(
                    status, 200,
                    "case {case:?}: expected CreateIngressPoint to answer 200, got {status} \
                     {out:?}"
                );
                let created = out["IngressPointId"]
                    .as_str()
                    .unwrap_or_else(|| panic!("case {case:?}: no IngressPointId: {out:?}"));
                let read = harness
                    .get(&case, json!({ "IngressPointId": created }))
                    .await;
                assert_eq!(
                    read["TlsPolicy"].as_str(),
                    Some(tls_policy),
                    "case {case:?}: the stored TLS policy must be reported, got {read:?}"
                );
            } else {
                assert_eq!(
                    status, 400,
                    "case {case:?}: expected a 400 refusal, got {status} {out:?}"
                );
                assert_eq!(
                    error_code(&out),
                    "ValidationException",
                    "case {case:?}: unexpected error code, got {out:?}"
                );
                assert_eq!(
                    error_message(&out),
                    "The FIPS value is only valid in US and Canada regions.",
                    "case {case:?}: unexpected message, got {out:?}"
                );
            }
        }
    }
}

/// `ClientToken` is `@idempotencyToken`: a retry of one create returns the endpoint the first
/// call made, and the same token presented with a different request is refused with the
/// modelled `ConflictException` rather than answered with the first request's endpoint.
#[tokio::test]
async fn a_client_token_makes_a_retry_return_the_first_ingress_point() {
    let harness = Harness::new();
    let (rule_set_id, traffic_policy_id) = harness.attachments("idempotency").await;

    // Rows: the member a second request under one token differs in — the name, the type and
    // its configuration, the TLS policy, the network, the tags, and a secret that differs
    // while nothing else does.
    let base = json!({
        "IngressPointName": "token-endpoint",
        "Type": "AUTH",
        "RuleSetId": rule_set_id,
        "TrafficPolicyId": traffic_policy_id,
        "IngressPointConfiguration": { "SmtpPassword": SMTP_PASSWORD },
        "TlsPolicy": "REQUIRED",
        "Tags": [{ "Key": "team", "Value": "mail" }],
    });
    let mut differing: Vec<(&str, Value)> = Vec::new();
    for (case, member, value) in [
        ("a different name", "IngressPointName", json!("token-other")),
        ("a different TLS policy", "TlsPolicy", json!("OPTIONAL")),
        (
            "a different network",
            "NetworkConfiguration",
            json!({ "PublicNetworkConfiguration": { "IpType": "DUAL_STACK" } }),
        ),
        ("different tags", "Tags", json!([{ "Key": "env", "Value": "test" }])),
        (
            "a different SMTP password",
            "IngressPointConfiguration",
            json!({ "SmtpPassword": "An0ther!Passw0rd" }),
        ),
        (
            "a different authentication altogether",
            "IngressPointConfiguration",
            json!({ "SecretArn": SECRET_ARN }),
        ),
    ] {
        let mut body = base.clone();
        body[member] = value;
        differing.push((case, body));
    }

    for (index, (case, other)) in differing.iter().enumerate() {
        let token = format!("token-{index}");
        let mut first = base.clone();
        first["ClientToken"] = json!(token);
        let ingress_point_id = harness.create(first.clone()).await;

        // The same request under the same token is a RETRY: it answers the first endpoint and
        // provisions no second one.
        let retried = harness.create(first).await;
        assert_eq!(
            retried, ingress_point_id,
            "case {case:?}: a retry must answer the first endpoint's id, got {retried}"
        );

        let mut second = other.clone();
        second["ClientToken"] = json!(token);
        let (status, out) = harness.call("CreateIngressPoint", second).await;
        assert_eq!(
            status, 409,
            "case {case:?}: expected a 409 refusal, got {status} {out:?}"
        );
        assert_eq!(
            error_code(&out),
            "ConflictException",
            "case {case:?}: unexpected error code, got {out:?}"
        );
        assert!(
            error_message(&out).contains(&ingress_point_id),
            "case {case:?}: the refusal must name the endpoint the token created, got {out:?}"
        );

        // A DIFFERENT token with that same second request is not a retry of anything: it
        // creates its own endpoint.
        let mut third = other.clone();
        third["ClientToken"] = json!(format!("{token}-other"));
        let other_id = harness.create(third).await;
        assert_ne!(
            other_id, ingress_point_id,
            "case {case:?}: another token must create its own endpoint, got {other_id}"
        );
    }

    assert_eq!(
        harness.stored_ingress_points(),
        2 * differing.len(),
        "each row must leave exactly its two endpoints in the store"
    );
}

/// An `IngressPointId` this store holds no endpoint under is refused with the modelled
/// `ResourceNotFoundException` (`@httpError 404`) and a message naming the id the request
/// asked for; the refusal creates nothing.
#[tokio::test]
async fn get_ingress_point_on_an_unknown_id_is_refused() {
    let harness = Harness::new();
    let (rule_set_id, traffic_policy_id) = harness.attachments("not-found").await;
    let ingress_point_id = harness
        .create(json!({
            "IngressPointName": "the-one-endpoint",
            "Type": "OPEN",
            "RuleSetId": rule_set_id,
            "TrafficPolicyId": traffic_policy_id,
        }))
        .await;

    // Rows spanning `IngressPointId`'s modelled 1..100 length: one character, an ordinary
    // name, a minted id with one character changed, a minted id with a character appended,
    // and the longest id the model admits.
    let mut tampered = ingress_point_id.clone();
    tampered.replace_range(0..1, "z");
    let unknown: [String; 5] = [
        "x".to_string(),
        "no-such-endpoint".to_string(),
        tampered,
        format!("{ingress_point_id}0"),
        "9".repeat(100),
    ];
    for candidate in unknown {
        let (status, out) = harness
            .call("GetIngressPoint", json!({ "IngressPointId": candidate }))
            .await;
        assert_eq!(
            status, 404,
            "case {candidate:?}: expected a 404 refusal, got {status} {out:?}"
        );
        assert_eq!(
            error_code(&out),
            "ResourceNotFoundException",
            "case {candidate:?}: unexpected error code, got {out:?}"
        );
        assert_eq!(
            error_message(&out),
            state::ingress_point_not_found_message(&candidate),
            "case {candidate:?}: unexpected message, got {out:?}"
        );
    }

    assert_eq!(
        harness.stored_ingress_points(),
        1,
        "a refused read must not create or drop an endpoint"
    );
}

/// The tags of a created ingress endpoint are the tag set its ARN addresses: the service's one
/// tag read reports what the create stored, and a tag write reaches that same set.
#[tokio::test]
async fn an_ingress_point_carries_the_tags_its_create_stored() {
    let harness = Harness::new();
    let (rule_set_id, traffic_policy_id) = harness.attachments("tags").await;

    // Rows: no tags at all, one tag, and several.
    let tag_sets: [(&str, Value, Value); 3] = [
        ("no tags", Value::Null, json!([])),
        (
            "one tag",
            json!([{ "Key": "team", "Value": "mail" }]),
            json!([{ "Key": "team", "Value": "mail" }]),
        ),
        (
            "several tags",
            json!([
                { "Key": "team", "Value": "mail" },
                { "Key": "env", "Value": "test" },
            ]),
            json!([
                { "Key": "team", "Value": "mail" },
                { "Key": "env", "Value": "test" },
            ]),
        ),
    ];

    for (index, (case, tags, expected)) in tag_sets.iter().enumerate() {
        let mut body = json!({
            "IngressPointName": format!("tagged-{index}"),
            "Type": "OPEN",
            "RuleSetId": rule_set_id,
            "TrafficPolicyId": traffic_policy_id,
        });
        if !tags.is_null() {
            body["Tags"] = tags.clone();
        }
        let ingress_point_id = harness.create(body).await;
        let arn = harness
            .get(case, json!({ "IngressPointId": ingress_point_id }))
            .await["IngressPointArn"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: the read must report an ARN"))
            .to_string();

        let (status, out) = harness
            .call("ListTagsForResource", json!({ "ResourceArn": arn }))
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: ListTagsForResource must answer 200, got {status} {out:?}"
        );
        assert_eq!(
            out["Tags"], *expected,
            "case {case:?}: expected Tags {expected:?}, got {out:?}"
        );

        // A tag written afterwards reaches the SAME set the create wrote into.
        let (status, out) = harness
            .call(
                "TagResource",
                json!({
                    "ResourceArn": arn,
                    "Tags": [{ "Key": "added", "Value": "later" }],
                }),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: TagResource must answer 200, got {status} {out:?}"
        );
        let (status, out) = harness
            .call("ListTagsForResource", json!({ "ResourceArn": arn }))
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: ListTagsForResource must answer 200, got {status} {out:?}"
        );
        let reported = out["Tags"]
            .as_array()
            .unwrap_or_else(|| panic!("case {case:?}: Tags must be a list, got {out:?}"));
        assert_eq!(
            reported.len(),
            expected.as_array().map(Vec::len).unwrap_or_default() + 1,
            "case {case:?}: the written tag must join the stored ones, got {out:?}"
        );
        assert!(
            reported.contains(&json!({ "Key": "added", "Value": "later" })),
            "case {case:?}: the written tag must be reported, got {out:?}"
        );
    }
}

/// A create that would take this account past the ingress-endpoint quota is refused with the
/// modelled `ServiceQuotaExceededException`, and the refusal does not corrupt what is already
/// stored.
#[tokio::test]
async fn creates_past_the_ingress_point_quota_are_refused() {
    let harness = Harness::new();
    let (rule_set_id, traffic_policy_id) = harness.attachments("quota").await;

    for index in 0..MAX_INGRESS_POINTS {
        harness
            .create(json!({
                "IngressPointName": format!("quota-{index}"),
                "Type": "OPEN",
                "RuleSetId": rule_set_id,
                "TrafficPolicyId": traffic_policy_id,
            }))
            .await;
    }

    // Rows: the next create, and one under a client token, so neither path past the quota
    // provisions an endpoint.
    let cases: [(&str, Value); 2] = [
        ("with no client token", Value::Null),
        ("under a client token", json!("past-the-quota")),
    ];
    for (case, token) in cases {
        let mut body = json!({
            "IngressPointName": "one-too-many",
            "Type": "OPEN",
            "RuleSetId": rule_set_id,
            "TrafficPolicyId": traffic_policy_id,
        });
        if !token.is_null() {
            body["ClientToken"] = token;
        }
        let (status, out) = harness.call("CreateIngressPoint", body).await;
        assert_eq!(
            status, 402,
            "case {case:?}: expected a 402 refusal, got {status} {out:?}"
        );
        assert_eq!(
            error_code(&out),
            "ServiceQuotaExceededException",
            "case {case:?}: unexpected error code, got {out:?}"
        );
        assert!(
            error_message(&out).contains(&MAX_INGRESS_POINTS.to_string()),
            "case {case:?}: the refusal must name the quota, got {out:?}"
        );
    }

    assert_eq!(
        harness.stored_ingress_points(),
        MAX_INGRESS_POINTS,
        "a refused create must leave the stored endpoints alone"
    );
}
