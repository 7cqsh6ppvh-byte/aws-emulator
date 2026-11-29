// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP coverage of the ONE rule both authorization reads of this service follow
//! for the identity member they share: a `cognitoIdentityPoolId` is resolved against the
//! service that HOLDS identity pools, so a pool Amazon Cognito Identity has is answered
//! about and one it does not have is refused HTTP 404 `ResourceNotFoundException` in the
//! holder's own sentence — never an authorization answer (an empty `effectivePolicies` list,
//! a decision made from an empty policy set) standing in for "no such pool".
//!
//! The two reads that take the member are `GetEffectivePolicies` (the policies in effect for
//! an identity) and `TestAuthorization` (the decision made from them), so every case asks
//! BOTH: one rule, one refusal, whichever read asks the question.
//!
//! Every case drives the real wire path — `MultiServiceRouter::dispatch` over a restJson1
//! request signed for the `iot` signing name, and over the `awsJson1_1` requests the holder
//! of identity pools serves — so what is asserted is what an AWS SDK client would see. Both
//! services are mounted on ONE engine, exactly as the assembled emulator mounts them.
//!
//! The tables span what the rule generalises over rather than one request: pool ids of
//! several well-formed shapes (an all-zero uuid, a uuid of another region, an id that is no
//! uuid at all, the id of a pool created and then deleted), a pool the holder has, and the
//! values that are no pool id at all — which stay the form refusal the rule leaves alone.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_cognitoidentity_awscognitoidentityservice::EmulatedService as CognitoIdentityService;
use service_com_amazonaws_iot_awsiotservice::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The region this suite signs for.
const REGION: &str = "eu-central-1";

/// The account id every emulated ARN carries (`emulator_server::EMULATOR_ACCOUNT_ID`).
const ACCOUNT_ID: &str = "000000000000";

/// The emulator under test: one shared engine with the IoT service and the holder of
/// identity pools mounted on it.
struct Emulator {
    router: MultiServiceRouter,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        router.set_request_authentication(false);
        router.register_service(EmulatedService::new(Arc::clone(&engine)));
        router.register_service(CognitoIdentityService::new(engine));
        Self { router }
    }

    /// One IoT request, signed for the `iot` scope that routes it to this service.
    async fn call(&self, method: &str, path: &str, body: Option<&Value>) -> Reply {
        let payload = body.map_or_else(Vec::new, |value| {
            serde_json::to_vec(value).expect("a request body serializes")
        });
        let request = http::Request::builder()
            .method(method)
            .uri(format!("https://iot.{REGION}.amazonaws.com{path}"))
            .header(
                "authorization",
                format!(
                    "AWS4-HMAC-SHA256 Credential=AKIDTESTIOT/20260101/{REGION}/iot/aws4_request, \
                     SignedHeaders=host;x-amz-date, Signature=0000"
                ),
            )
            .header("content-type", "application/json")
            .body(bytes::Bytes::from(payload))
            .expect("a well-formed request");
        Reply::of(self.router.dispatch(request).await)
    }

    /// One request to the HOLDER of identity pools: `POST /` on `awsJson1_1`, signed for the
    /// `cognito-identity` scope that routes it to that service.
    async fn holder(&self, target: &str, body: &Value) -> Reply {
        let request = http::Request::builder()
            .method("POST")
            .uri(format!(
                "https://cognito-identity.{REGION}.amazonaws.com/"
            ))
            .header("content-type", "application/x-amz-json-1.1")
            .header("x-amz-target", format!("AWSCognitoIdentityService.{target}"))
            .header(
                "authorization",
                format!(
                    "AWS4-HMAC-SHA256 \
                     Credential=AKIDTESTIOT/20260101/{REGION}/cognito-identity/aws4_request, \
                     SignedHeaders=host;x-amz-target, Signature=0000"
                ),
            )
            .body(bytes::Bytes::from(
                serde_json::to_vec(body).expect("a request body serializes"),
            ))
            .expect("a well-formed request");
        Reply::of(self.router.dispatch(request).await)
    }

    /// Amazon Cognito Identity's `CreateIdentityPool`, through the one caller of that API
    /// this suite tree has (`crate::effective_policies::created_identity_pool`).
    async fn given_identity_pool(&self, identity_pool_name: &str) -> String {
        crate::effective_policies::created_identity_pool(&self.router, REGION, identity_pool_name)
            .await
    }

    /// `CreatePolicy`: `POST /policies/{policyName}`, answering the document it stored.
    async fn given_policy(&self, policy_name: &str) -> String {
        let document = json!({
            "Version": "2012-10-17",
            "Statement": [{
                "Effect": "Allow",
                "Action": "iot:Subscribe",
                "Resource": format!("arn:aws:iot:{REGION}:{ACCOUNT_ID}:topicfilter/sensors/*"),
            }],
        })
        .to_string();
        let created = self
            .call(
                "POST",
                &format!("/policies/{policy_name}"),
                Some(&json!({ "policyDocument": document })),
            )
            .await;
        assert_eq!(
            created.status, 200,
            "case {policy_name:?}: CreatePolicy must answer 200, got {created:?}"
        );
        document
    }

    /// `AttachPolicy`: `PUT /target-policies/{policyName}`.
    async fn given_attachment(&self, policy_name: &str, target: &str) {
        let attached = self
            .call(
                "PUT",
                &format!("/target-policies/{policy_name}"),
                Some(&json!({ "target": target })),
            )
            .await;
        assert_eq!(
            attached.status, 200,
            "case {policy_name:?}->{target:?}: AttachPolicy must answer 200, got {attached:?}"
        );
    }

    /// `GetEffectivePolicies`: `POST /effective-policies`, asked about one pool id.
    async fn effective_policies_of(&self, pool_id: &str) -> Reply {
        self.call(
            "POST",
            "/effective-policies",
            Some(&json!({ "cognitoIdentityPoolId": pool_id })),
        )
        .await
    }

    /// `TestAuthorization`: `POST /test-authorization`, asked about one pool id.
    async fn decision_for(&self, pool_id: &str) -> Reply {
        self.call(
            "POST",
            "/test-authorization",
            Some(&json!({
                "cognitoIdentityPoolId": pool_id,
                "authInfos": [{
                    "actionType": "SUBSCRIBE",
                    "resources": [
                        format!("arn:aws:iot:{REGION}:{ACCOUNT_ID}:topicfilter/sensors/room-1"),
                    ],
                }],
            })),
        )
        .await
    }
}

/// One response, reduced to what a client branches on.
#[derive(Debug)]
struct Reply {
    status: u16,
    error_code: Option<String>,
    body: Value,
}

impl Reply {
    fn of(response: http::Response<bytes::Bytes>) -> Self {
        let status = response.status().as_u16();
        // `x-amzn-errortype` may carry the shape name qualified by the service's doc
        // namespace; a client reads the shape name before the `:`.
        let error_code = response
            .headers()
            .get("x-amzn-errortype")
            .and_then(|value| value.to_str().ok())
            .map(|code| code.split(':').next().unwrap_or(code).to_string());
        let bytes = response.into_body();
        let body = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap_or(Value::Null)
        };
        Self {
            status,
            error_code,
            body,
        }
    }

    /// The `message` of an error body, empty for a body that carries none.
    fn message(&self) -> String {
        self.body
            .get("message")
            .or_else(|| self.body.get("Message"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    }

    /// The `policyName` of every reported effective policy, in the order reported.
    fn effective_policy_names(&self) -> Vec<String> {
        member_of(&self.body, "effectivePolicies", "policyName")
    }

    /// The `policyDocument` reported for the single effective policy, if there is one.
    fn effective_policy_documents(&self) -> Vec<String> {
        member_of(&self.body, "effectivePolicies", "policyDocument")
    }

    /// The `authDecision` of every reported result, in the order reported.
    fn decisions(&self) -> Vec<String> {
        member_of(&self.body, "authResults", "authDecision")
    }

    /// The `policyName` of every policy that allowed the single reported decision.
    fn allowing_policies(&self) -> Vec<String> {
        self.body
            .get("authResults")
            .and_then(Value::as_array)
            .map(|results| {
                results
                    .iter()
                    .flat_map(|result| {
                        member_of(
                            result.get("allowed").unwrap_or(&Value::Null),
                            "policies",
                            "policyName",
                        )
                    })
                    .collect()
            })
            .unwrap_or_default()
    }
}

/// One string `member` of every entry of the `list` of `body`, in order.
fn member_of(body: &Value, list: &str, member: &str) -> Vec<String> {
    body.get(list)
        .and_then(Value::as_array)
        .map(|entries| {
            entries
                .iter()
                .map(|entry| {
                    entry
                        .get(member)
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string()
                })
                .collect()
        })
        .unwrap_or_default()
}

/// A pool the holder HAS is answered about by both reads, from the attachment relation —
/// and asking changes nothing a later caller sees.
#[tokio::test]
async fn a_pool_the_holder_has_is_answered_about_by_both_reads() {
    let emulator = Emulator::new();
    let pool_id = emulator.given_identity_pool("governed-identities").await;
    let document = emulator.given_policy("pool-policy").await;
    emulator.given_attachment("pool-policy", &pool_id).await;

    for attempt in ["the first read", "a repeated read"] {
        let answered = emulator.effective_policies_of(&pool_id).await;
        assert_eq!(
            answered.status, 200,
            "case {attempt} of GetEffectivePolicies: expected HTTP 200, got {answered:?}"
        );
        assert_eq!(
            answered.effective_policy_names(),
            vec!["pool-policy".to_string()],
            "case {attempt} of GetEffectivePolicies: expected the pool's attachment, got \
             {answered:?}"
        );
        assert_eq!(
            answered.effective_policy_documents(),
            vec![document.clone()],
            "case {attempt} of GetEffectivePolicies: expected the stored document, got \
             {answered:?}"
        );

        let decided = emulator.decision_for(&pool_id).await;
        assert_eq!(
            decided.status, 200,
            "case {attempt} of TestAuthorization: expected HTTP 200, got {decided:?}"
        );
        assert_eq!(
            decided.decisions(),
            vec!["ALLOWED".to_string()],
            "case {attempt} of TestAuthorization: expected ALLOWED, got {decided:?}"
        );
        assert_eq!(
            decided.allowing_policies(),
            vec!["pool-policy".to_string()],
            "case {attempt} of TestAuthorization: expected the pool's policy to allow it, got \
             {decided:?}"
        );
    }
}

/// A well-formed pool id the holder does NOT have is refused by both reads, with the status
/// and code these operations model for a missing resource and the holder's own sentence.
#[tokio::test]
async fn a_pool_the_holder_does_not_have_is_refused_by_both_reads() {
    let emulator = Emulator::new();
    // The holder has one pool, and a policy is attached to the id of another: neither an
    // unrelated pool nor a recorded attachment makes an unheld id answerable.
    let held = emulator.given_identity_pool("governed-identities").await;
    emulator.given_policy("pool-policy").await;

    // A pool created and then DELETED is one the holder no longer has, so it joins the rows.
    let deleted = emulator.given_identity_pool("retired-identities").await;
    emulator.given_attachment("pool-policy", &deleted).await;
    let removed = emulator
        .holder("DeleteIdentityPool", &json!({ "IdentityPoolId": deleted }))
        .await;
    assert_eq!(
        removed.status, 200,
        "case the deleted pool: DeleteIdentityPool must answer 200, got {removed:?}"
    );

    // The rows span the well-formed `<region>:<id>` shapes a pool is named by: the all-zero
    // uuid, a uuid of another region, an id that is no uuid at all, and the deleted pool's
    // own id.
    let unheld = [
        format!("{REGION}:00000000-0000-0000-0000-000000000000"),
        "us-west-2:1a2b3c4d-5e6f-4081-92a3-b4c5d6e7f809".to_string(),
        format!("{REGION}:pool1"),
        deleted,
    ];
    assert!(
        !unheld.contains(&held),
        "case the held pool: the rows must name no pool the holder has, got {held:?}"
    );

    for pool_id in &unheld {
        for (read, refused) in [
            (
                "GetEffectivePolicies",
                emulator.effective_policies_of(pool_id).await,
            ),
            ("TestAuthorization", emulator.decision_for(pool_id).await),
        ] {
            assert_eq!(
                refused.status, 404,
                "case {pool_id:?} at {read}: expected HTTP 404, got {refused:?}"
            );
            assert_eq!(
                refused.error_code.as_deref(),
                Some("ResourceNotFoundException"),
                "case {pool_id:?} at {read}: expected ResourceNotFoundException, got {refused:?}"
            );
            assert_eq!(
                refused.message(),
                format!("IdentityPool '{pool_id}' not found."),
                "case {pool_id:?} at {read}: unexpected refusal, got {refused:?}"
            );
        }
    }
}

/// The refusal is the HOLDER's: the sentence an IoT read states for a pool id is the one the
/// holder's own read of that id states, rather than a second wording kept here.
#[tokio::test]
async fn the_refusal_is_the_one_the_holder_states() {
    let emulator = Emulator::new();

    // Ids the holder's own `IdentityPoolId` pattern admits, so its read reaches the same
    // miss rather than a constraint refusal: the all-zero uuid and one of another region.
    let unheld = [
        format!("{REGION}:00000000-0000-0000-0000-000000000000"),
        "us-west-2:1a2b3c4d-5e6f-4081-92a3-b4c5d6e7f809".to_string(),
    ];

    for pool_id in &unheld {
        let holder = emulator
            .holder(
                "DescribeIdentityPool",
                &json!({ "IdentityPoolId": pool_id }),
            )
            .await;
        assert_eq!(
            holder.error_code.as_deref(),
            Some("ResourceNotFoundException"),
            "case {pool_id:?}: the holder's own read must report the pool missing, got \
             {holder:?}"
        );

        for (read, refused) in [
            (
                "GetEffectivePolicies",
                emulator.effective_policies_of(pool_id).await,
            ),
            ("TestAuthorization", emulator.decision_for(pool_id).await),
        ] {
            // The STATUS is each operation's own modelled one — `ResourceNotFoundException`
            // is HTTP 404 on these reads — while the SENTENCE is the holder's, stated once
            // where identity pools live.
            assert_eq!(
                refused.status, 404,
                "case {pool_id:?} at {read}: expected HTTP 404, got {refused:?}"
            );
            assert_eq!(
                refused.error_code, holder.error_code,
                "case {pool_id:?} at {read}: expected the holder's error code {:?}, got \
                 {refused:?}",
                holder.error_code
            );
            assert_eq!(
                refused.message(),
                holder.message(),
                "case {pool_id:?} at {read}: expected the holder's sentence {:?}, got {refused:?}",
                holder.message()
            );
        }
    }
}

/// A value that is no pool id AT ALL is the form refusal, before the holder is asked: the
/// existence read refines the resolution rather than replacing it.
#[tokio::test]
async fn a_value_that_names_no_pool_stays_the_form_refusal() {
    let emulator = Emulator::new();

    // The rows span the ways a value fails to be the `<region>:<id>` form: no separator at
    // all, an empty region, an empty id, and a region carrying characters no region has.
    let malformed = ["not-a-pool", ":1a2b3c4d", "eu-central-1:", "EU:abcd"];

    for value in malformed {
        for (read, refused) in [
            (
                "GetEffectivePolicies",
                emulator.effective_policies_of(value).await,
            ),
            ("TestAuthorization", emulator.decision_for(value).await),
        ] {
            assert_eq!(
                refused.status, 400,
                "case {value:?} at {read}: expected HTTP 400, got {refused:?}"
            );
            assert_eq!(
                refused.error_code.as_deref(),
                Some("InvalidRequestException"),
                "case {value:?} at {read}: expected InvalidRequestException, got {refused:?}"
            );
            assert_eq!(
                refused.message(),
                format!(
                    "Invalid CognitoIdentityPoolId: {value}. A Cognito identity pool id has \
                     the form region:id"
                ),
                "case {value:?} at {read}: unexpected refusal, got {refused:?}"
            );
        }
    }
}
