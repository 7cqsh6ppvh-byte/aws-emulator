// SPDX-License-Identifier: CC0-1.0

//! That EVERY Config rule a client writes reaches a verdict about its subject, whatever
//! else the account owed the clock at the instant the write landed.
//!
//! RULE: the evaluation pass Config invokes when a rule is written — "when you create a
//! rule, Config evaluates your resources against the rule automatically" — is owed until a
//! pass has EVALUATED that rule, so the rule records the verdict its subject's
//! configuration implies however the writes fall beside the passes the account's clock
//! owes; the clock reaching the instant a pass completes at records no verdict of its own,
//! so it cannot be what discharges the pass. A client that writes a rule and polls its
//! compliance is therefore never left polling an answer that cannot arrive.
//!
//! The rows of the first test differ along what the rule generalises over: how many rules
//! one burst of writes creates (one, two, three, four), which account-wide managed rule of
//! the catalogue each of them names, whether another Config call separates the writes, and
//! what the account's own configuration and each rule's parameters make the verdict
//! (`COMPLIANT` as well as `NON_COMPLIANT`). The second test covers the other way a pass
//! is invoked: a rule WRITTEN AGAIN over itself, whose next verdict is the one its new
//! parameters imply.
//!
//! The suite lives here because the behaviour spans crates: AWS Config holds the rules and
//! the verdicts, IAM holds the account's password policy and the role the configuration
//! recorder runs as, and AWS CloudTrail holds the account's trails — the configurations
//! those rules are evaluated against. Every call is made the way a client makes it, over
//! the wire through the same `MultiServiceRouter` the production router builds.
//!
//! Nothing here asserts on elapsed time: each wait is for the CONDITION the clock owes — a
//! rule holding a verdict about the account — looked for again and again through
//! [`poll_until`], which gives up after a number of LOOKS rather than after a span of the
//! wall clock, so a loaded host only makes the same looks take longer.

use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The awsQuery form encoder this crate writes ONCE (`tests/all/query_wire.rs`): a suite that
// writes its own drifts from the others.
use super::query_wire::form_encode;

/// The Region every request here is signed for, and so the Region each resource belongs to.
const REGION: &str = "us-east-1";

/// Config's `X-Amz-Target` prefix, from its model's service shape, and the signing name its
/// credential scope carries.
const CONFIG_TARGET_PREFIX: &str = "StarlingDoveService";

/// IAM's awsQuery API version, from that crate's `OPERATIONS.md` wire-protocol section.
const IAM_VERSION: &str = "2010-05-08";

/// The resource type Config evaluates an account-wide rule against: the account
/// pseudo-resource type ("Config accepts `AWS::::Account` resource type").
const ACCOUNT_RESOURCE_TYPE: &str = "AWS::::Account";

/// `ComplianceType` values an account-wide rule places the account at
/// (`smithy_query(query="shape", shape="ComplianceType")`).
const COMPLIANT: &str = "COMPLIANT";
/// See [`COMPLIANT`].
const NON_COMPLIANT: &str = "NON_COMPLIANT";

/// The account-wide AWS managed rules this emulator evaluates, from the *List of Config
/// Managed Rules* that `Source$SourceIdentifier` points at: `CLOUD_TRAIL_ENABLED` ("Checks
/// if an CloudTrail trail is enabled in your Amazon Web Services account") and
/// `IAM_PASSWORD_POLICY` ("Checks if the account password policy for users meets the
/// specified requirements indicated in the parameters").
const CLOUD_TRAIL_ENABLED: &str = "CLOUD_TRAIL_ENABLED";
/// See [`CLOUD_TRAIL_ENABLED`].
const IAM_PASSWORD_POLICY: &str = "IAM_PASSWORD_POLICY";

/// The parameter `IAM_PASSWORD_POLICY` takes that the rows below state, as the managed
/// rule's own documentation spells it.
const MINIMUM_PASSWORD_LENGTH: &str = "MinimumPasswordLength";

/// How many characters the password policy the rows that set one require.
const POLICY_LENGTH: u32 = 14;

/// How many times one wait of this suite LOOKS for its condition before giving up.
///
/// The bound is on LOOKS, not on elapsed time: the span waited out here is one the
/// emulator's own clock owes — an evaluation pass — and each look sleeps [`POLL_INTERVAL`]
/// before the next, so a handful of looks covers that span on any host while a slow or
/// loaded one simply takes longer over the same number of looks instead of failing a test.
/// Generously past what the span needs, so this bounds only a condition that cannot arrive.
const POLL_LOOKS: usize = 2_000;

/// How long a poll waits between reads: short enough that the wait is the condition's own,
/// long enough not to spin.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// Look again until `look` answers the value the wait is for, or [`POLL_LOOKS`] looks have
/// gone by — panicking with `case`, what was waited for and what the last look saw.
async fn poll_until<T, F, Fut>(case: &str, waiting_for: &str, mut look: F) -> T
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<T, String>>,
{
    let mut last = String::new();
    for _ in 0..POLL_LOOKS {
        match look().await {
            Ok(found) => return found,
            Err(seen) => last = seen,
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
    panic!("case {case:?}: looked {POLL_LOOKS} times for {waiting_for}; last saw {last}");
}

/// Config, IAM and CloudTrail over ONE engine.
fn build_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // Signing is not the subject here, so signatures are not verified; the credential scope
    // is still carried, because it is what names the Region and routes the request.
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_cloudtrail_cloudtrail_20131101::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(
        service_com_amazonaws_configservice_starlingdoveservice::EmulatedService::new(engine),
    );
    router
}

/// A SigV4 `Authorization` header whose credential scope names `service` in [`REGION`], which
/// is what routes the request and what each handler reads its Region from.
fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20260101/{REGION}/{service}/aws4_request, \
         SignedHeaders=host, Signature=not-verified"
    )
}

/// One Config call, answering its status and body: `POST /` carrying the target header the
/// SDKs send.
async fn config(router: &MultiServiceRouter, operation: &str, request: &Value) -> (u16, Value) {
    let http_request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("config.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.1")
        .header(
            "x-amz-target",
            format!("{CONFIG_TARGET_PREFIX}.{operation}"),
        )
        .header("authorization", authorization("config"))
        .body(Bytes::from(
            serde_json::to_vec(request).expect("the request serializes"),
        ))
        .expect("a well-formed request");
    let response = router.dispatch(http_request).await;
    let status = response.status().as_u16();
    let parsed = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    (status, parsed)
}

/// One Config call that must be served.
async fn config_ok(
    router: &MultiServiceRouter,
    case: &str,
    operation: &str,
    request: &Value,
) -> Value {
    let (status, body) = config(router, operation, request).await;
    assert_eq!(
        status, 200,
        "case {case:?}: {operation} must be served, got {status} with {body}"
    );
    body
}

/// One awsQuery call to IAM, every component percent-encoded so a document travels verbatim.
async fn iam(router: &MultiServiceRouter, action: &str, members: &[(&str, &str)]) -> (u16, String) {
    let mut body = format!("Action={action}&Version={IAM_VERSION}");
    for (name, value) in members {
        body.push('&');
        body.push_str(&form_encode(name));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("iam.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization("iam"))
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    (status, String::from_utf8_lossy(response.body()).to_string())
}

/// One IAM call that must be served.
async fn iam_ok(router: &MultiServiceRouter, case: &str, action: &str, members: &[(&str, &str)]) {
    let (status, answered) = iam(router, action, members).await;
    assert_eq!(
        status, 200,
        "case {case:?}: setup {action} must succeed, got {status} with {answered}"
    );
}

/// The trust policy that lets Config assume the configuration recorder's role: one `Allow`
/// of `sts:AssumeRole` to the Config service principal.
fn config_trust_policy() -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "Service": "config.amazonaws.com" },
            "Action": "sts:AssumeRole",
        }],
    })
    .to_string()
}

/// Hold the configuration recorder every Config rule write needs ("You must create a
/// configuration recorder before you can create or update a Config rule"), with a role IAM
/// holds and Config can assume.
///
/// The recorder is NOT started: the pass that evaluates an account-wide rule is the one the
/// rule's own write owes, and the account's configuration is no resource a recorder
/// discovers — so nothing but that pass is owed here, which is what makes this suite about
/// the pass a write owes and nothing else.
async fn with_a_configuration_recorder(router: &MultiServiceRouter, case: &str) {
    let role = "sim2real-config-recorder-role";
    iam_ok(
        router,
        case,
        "CreateRole",
        &[
            ("RoleName", role),
            ("AssumeRolePolicyDocument", &config_trust_policy()),
        ],
    )
    .await;
    let role_arn = format!("arn:aws:iam::{}:role/{role}", engine::emulator_account_id());
    config_ok(
        router,
        case,
        "PutConfigurationRecorder",
        &json!({
            "ConfigurationRecorder": {
                "name": "the-recorder",
                "roleARN": role_arn,
                "recordingGroup": { "allSupported": true },
            }
        }),
    )
    .await;
}

/// The `PutConfigRule` body for the account-wide managed rule `identifier` under `name`,
/// stating `parameters` as its `InputParameters` where the write carries any.
fn account_rule(name: &str, identifier: &str, parameters: Option<String>) -> Value {
    let mut rule = json!({
        "ConfigRuleName": name,
        "Source": { "Owner": "AWS", "SourceIdentifier": identifier },
    });
    if let Some(parameters) = parameters {
        rule["InputParameters"] = json!(parameters);
    }
    json!({ "ConfigRule": rule })
}

/// The verdicts `rule` holds about the ACCOUNT right now, as the compliance details read
/// reports them.
async fn account_verdicts(router: &MultiServiceRouter, case: &str, rule: &str) -> Vec<String> {
    let account = engine::emulator_account_id();
    let body = config_ok(
        router,
        case,
        "GetComplianceDetailsByConfigRule",
        &json!({ "ConfigRuleName": rule }),
    )
    .await;
    body["EvaluationResults"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|result| {
            let qualifier = &result["EvaluationResultIdentifier"]["EvaluationResultQualifier"];
            let is_account = qualifier["ResourceType"].as_str() == Some(ACCOUNT_RESOURCE_TYPE)
                && qualifier["ResourceId"].as_str() == Some(account);
            is_account.then(|| {
                result["ComplianceType"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string()
            })
        })
        .collect()
}

/// Wait until `rule` holds a verdict about the ACCOUNT and answer it: the evaluation is a
/// pass the clock owes, so the suite looks again until it has happened rather than waiting
/// out a fixed span.
async fn account_verdict(router: &MultiServiceRouter, case: &str, rule: &str) -> String {
    poll_until(
        case,
        &format!("the rule {rule:?} to place the account at a verdict"),
        || async {
            let held = account_verdicts(router, case, rule).await;
            held.first()
                .cloned()
                .ok_or_else(|| format!("the verdicts {held:?}"))
        },
    )
    .await
}

/// One rule a row writes: the name it is written under, the managed rule it names, the
/// requirements its own `InputParameters` state, and the verdict it must place the account
/// at.
struct Written {
    rule: &'static str,
    identifier: &'static str,
    minimum_password_length: Option<u32>,
    verdict: &'static str,
}

/// The `InputParameters` this write states, or `None` where it states none.
fn parameters_of(written: &Written) -> Option<String> {
    written
        .minimum_password_length
        .map(|length| json!({ MINIMUM_PASSWORD_LENGTH: length.to_string() }).to_string())
}

/// One row: the account's own configuration, the rules one burst of writes creates, and
/// whether another Config call separates those writes.
struct Row {
    case: &'static str,
    /// The minimum length the account's password policy requires, or `None` for an account
    /// that has set no password policy at all.
    policy_length: Option<u32>,
    writes: Vec<Written>,
    /// Whether a Config READ is made between the writes, which is one more way the writes
    /// fall differently beside the pass each of them owes.
    read_between_writes: bool,
}

/// One `Written` entry, spelled out so the rows below read as a table.
fn written(
    rule: &'static str,
    identifier: &'static str,
    minimum_password_length: Option<u32>,
    verdict: &'static str,
) -> Written {
    Written {
        rule,
        identifier,
        minimum_password_length,
        verdict,
    }
}

/// Every row of the table.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "one rule written on its own",
            policy_length: None,
            writes: vec![written("only-rule", IAM_PASSWORD_POLICY, None, NON_COMPLIANT)],
            read_between_writes: false,
        },
        Row {
            case: "two rules written one after the other",
            policy_length: None,
            writes: vec![
                written("first-rule", CLOUD_TRAIL_ENABLED, None, NON_COMPLIANT),
                written("second-rule", CLOUD_TRAIL_ENABLED, None, NON_COMPLIANT),
            ],
            read_between_writes: false,
        },
        Row {
            case: "four rules of both managed rules of the catalogue",
            policy_length: None,
            writes: vec![
                written("trail-rule", CLOUD_TRAIL_ENABLED, None, NON_COMPLIANT),
                written("password-rule", IAM_PASSWORD_POLICY, None, NON_COMPLIANT),
                written("another-trail-rule", CLOUD_TRAIL_ENABLED, None, NON_COMPLIANT),
                written(
                    "another-password-rule",
                    IAM_PASSWORD_POLICY,
                    None,
                    NON_COMPLIANT,
                ),
            ],
            read_between_writes: false,
        },
        Row {
            case: "two rules with a read between the writes",
            policy_length: None,
            writes: vec![
                written("read-first-rule", IAM_PASSWORD_POLICY, None, NON_COMPLIANT),
                written("read-second-rule", CLOUD_TRAIL_ENABLED, None, NON_COMPLIANT),
            ],
            read_between_writes: true,
        },
        Row {
            case: "three rules over an account that has set a password policy",
            policy_length: Some(POLICY_LENGTH),
            writes: vec![
                // The policy is longer than this rule asks for, so the rule finds the
                // account compliant.
                written(
                    "met-rule",
                    IAM_PASSWORD_POLICY,
                    Some(POLICY_LENGTH - 6),
                    COMPLIANT,
                ),
                // And shorter than this one asks for.
                written(
                    "unmet-rule",
                    IAM_PASSWORD_POLICY,
                    Some(POLICY_LENGTH + 6),
                    NON_COMPLIANT,
                ),
                written("audit-rule", CLOUD_TRAIL_ENABLED, None, NON_COMPLIANT),
            ],
            read_between_writes: false,
        },
    ]
}

#[tokio::test]
async fn every_rule_a_burst_of_writes_creates_reaches_its_verdict() {
    for row in rows() {
        let Row {
            case,
            policy_length,
            writes,
            read_between_writes,
        } = row;
        // One account per row: what a rule judges is the account's own configuration, so
        // each row is provisioned from nothing.
        let router = build_router();
        with_a_configuration_recorder(&router, case).await;
        // The account's configuration is in place BEFORE any rule is written, so the pass
        // each write owes evaluates the configuration the row is about.
        if let Some(length) = policy_length {
            iam_ok(
                &router,
                case,
                "UpdateAccountPasswordPolicy",
                &[(MINIMUM_PASSWORD_LENGTH, &length.to_string())],
            )
            .await;
        }

        for (index, write) in writes.iter().enumerate() {
            config_ok(
                &router,
                case,
                "PutConfigRule",
                &account_rule(write.rule, write.identifier, parameters_of(write)),
            )
            .await;
            // A read between the writes: it reports what the rule holds so far, which is
            // nothing to assert on yet, and it is one more call falling between the pass
            // each write owes.
            if read_between_writes && index + 1 < writes.len() {
                account_verdicts(&router, case, write.rule).await;
            }
        }

        // EVERY rule the burst wrote reaches its own verdict, whichever of them the pass
        // that ran first reached.
        for write in &writes {
            let placed = account_verdict(&router, case, write.rule).await;
            assert_eq!(
                placed, write.verdict,
                "case {case:?}: expected the rule {:?} to place the account at {}, got {placed}",
                write.rule, write.verdict
            );
        }
    }
}

#[tokio::test]
async fn a_rule_written_again_reaches_the_verdict_its_new_parameters_imply() {
    let case = "a rule written again over itself";
    let rule = "rewritten-rule";
    let router = build_router();
    with_a_configuration_recorder(&router, case).await;
    iam_ok(
        &router,
        case,
        "UpdateAccountPasswordPolicy",
        &[(MINIMUM_PASSWORD_LENGTH, &POLICY_LENGTH.to_string())],
    )
    .await;

    // The first write asks for less than the account's policy requires, so the pass it
    // owes finds the account compliant.
    config_ok(
        &router,
        case,
        "PutConfigRule",
        &account_rule(
            rule,
            IAM_PASSWORD_POLICY,
            Some(json!({ MINIMUM_PASSWORD_LENGTH: (POLICY_LENGTH - 6).to_string() }).to_string()),
        ),
    )
    .await;
    let placed = account_verdict(&router, case, rule).await;
    assert_eq!(
        placed, COMPLIANT,
        "case {case:?}: a policy longer than the rule asks for is compliant, got {placed}"
    );

    // Writing the rule again invokes a pass of its own — an update "re-evaluates against
    // the new definition" — and that pass places the account at what the NEW parameters
    // imply, whatever the first one recorded.
    config_ok(
        &router,
        case,
        "PutConfigRule",
        &account_rule(
            rule,
            IAM_PASSWORD_POLICY,
            Some(json!({ MINIMUM_PASSWORD_LENGTH: (POLICY_LENGTH + 6).to_string() }).to_string()),
        ),
    )
    .await;
    let replaced = poll_until(
        case,
        "the rule to place the account at the verdict its new parameters imply",
        || async {
            let held = account_verdicts(&router, case, rule).await;
            match held.first() {
                Some(verdict) if verdict.as_str() == NON_COMPLIANT => Ok(verdict.clone()),
                _ => Err(format!("the verdicts {held:?}")),
            }
        },
    )
    .await;
    assert_eq!(
        replaced, NON_COMPLIANT,
        "case {case:?}: a policy shorter than the rule now asks for is non-compliant, got \
         {replaced}"
    );
}
