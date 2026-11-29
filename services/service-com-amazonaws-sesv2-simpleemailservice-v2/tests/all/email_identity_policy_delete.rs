// SPDX-License-Identifier: CC0-1.0

//! `DeleteEmailIdentityPolicy`, end to end over HTTP.
//!
//! Every case drives the real wire path — `MultiServiceRouter::dispatch` with this
//! service registered — so routing, label decoding, the handler and serialization are all
//! exercised, and what the call left behind is read back through the identity's own policy
//! readers.
//!
//! The rule these cases pin: the call removes the ONE policy the request names from the
//! identity it names and nothing else, and it "returns successfully even if a policy with
//! the specified name does not exist" (the operation's own documentation), so a name the
//! identity carries nothing under is a success that changes nothing and a repeated delete
//! is the same success. An identity the account holds none of is the modelled 404 with the
//! sentence the identity's policy plane states a missing identity in, and a policy name
//! outside the documented character set is the modelled 400 — neither removing anything.
//!
//! The tables below span what the rule generalises over: the form of the identity (a
//! domain, a subdomain and a mailbox), how many policies it carries, which of them is
//! deleted and in which order, a name nothing was ever stored under, and the two refusal
//! classes.

use std::collections::BTreeMap;
use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_sesv2_simpleemailservice_v2::state::{
    email_identity_not_found, identity_key, ComAmazonawsSesv2SimpleemailserviceV2State,
};
use service_com_amazonaws_sesv2_simpleemailservice_v2::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// One answered request: the status, the error shape when there was one, and the parsed
/// body.
struct Reply {
    status: u16,
    error_type: Option<String>,
    body: Value,
}

impl Reply {
    /// The modelled error code the response names, or an empty string on success.
    fn error_code(&self) -> String {
        let raw = self
            .error_type
            .as_deref()
            .or_else(|| self.body.get("__type").and_then(Value::as_str))
            .unwrap_or_default();
        let name = raw.split('#').next_back().unwrap_or(raw);
        name.split(':').next().unwrap_or(name).to_string()
    }

    /// The message the error carried.
    fn message(&self) -> String {
        self.body
            .get("message")
            .or_else(|| self.body.get("Message"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    }

    /// The `Policies` map the response reports, as name against document.
    fn policies(&self) -> BTreeMap<String, String> {
        self.body
            .get("Policies")
            .and_then(Value::as_object)
            .map(|members| {
                members
                    .iter()
                    .map(|(name, document)| {
                        (
                            name.clone(),
                            document.as_str().unwrap_or_default().to_string(),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default()
    }
}

/// The emulated service behind its router, plus the shared engine so a case can read what
/// a handler persisted.
struct Ses {
    engine: Arc<engine::InMemoryEngine>,
    router: MultiServiceRouter,
}

impl Ses {
    fn new() -> Self {
        let engine = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        // These cases exercise handler behaviour, not SigV4.
        router.set_request_authentication(false);
        router.register_service(EmulatedService::new(Arc::clone(&engine)));
        Self { engine, router }
    }

    async fn call(&self, method: &str, path: &str, body: Option<Value>) -> Reply {
        let payload = match &body {
            Some(value) => bytes::Bytes::from(serde_json::to_vec(value).expect("serialize body")),
            None => bytes::Bytes::new(),
        };
        let request = http::Request::builder()
            .method(method)
            .uri(format!("https://email.us-east-1.amazonaws.com{path}"))
            .header("host", "email.us-east-1.amazonaws.com")
            .header("content-type", "application/json")
            // The SigV4 credential scope is what routes the request to the `ses`
            // signing name; the signature itself is not checked here.
            .header(
                "authorization",
                "AWS4-HMAC-SHA256 Credential=AKIAEMULATOR0000000/20260101/us-east-1/ses/aws4_request, SignedHeaders=host, Signature=00",
            )
            .body(payload)
            .expect("build request");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let error_type = response
            .headers()
            .get("x-amzn-errortype")
            .and_then(|value| value.to_str().ok())
            .map(str::to_string);
        let bytes = response.into_body();
        let body = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap_or(Value::Null)
        };
        Reply {
            status,
            error_type,
            body,
        }
    }

    /// Start verifying an identity, so the account holds it.
    async fn create_identity(&self, identity: &str) -> Reply {
        self.call(
            "POST",
            "/v2/email/identities",
            Some(json!({"EmailIdentity": identity})),
        )
        .await
    }

    async fn create_policy(&self, identity: &str, name: &str, document: &str) -> Reply {
        self.call(
            "POST",
            &format!("/v2/email/identities/{identity}/policies/{name}"),
            Some(json!({"Policy": document})),
        )
        .await
    }

    /// The operation under test: `DELETE` on the policy's own path.
    async fn delete_policy(&self, identity: &str, name: &str) -> Reply {
        self.call(
            "DELETE",
            &format!("/v2/email/identities/{identity}/policies/{name}"),
            None,
        )
        .await
    }

    async fn get_policies(&self, identity: &str) -> Reply {
        self.call(
            "GET",
            &format!("/v2/email/identities/{identity}/policies"),
            None,
        )
        .await
    }

    /// The policies the store itself holds for `identity`, for an assertion that must not
    /// depend on a reporting operation.
    fn stored_policies(&self, identity: &str) -> BTreeMap<String, String> {
        let state = self
            .engine
            .state::<ComAmazonawsSesv2SimpleemailserviceV2State>();
        let store = state.lock();
        store
            .identities
            .get(&identity_key(identity))
            .map(|record| record.policies.clone())
            .unwrap_or_default()
            .into_iter()
            .collect()
    }
}

/// A sending-authorization policy whose statement names `principal`.
fn policy_for(principal: &str) -> String {
    format!(
        "{{\"Version\":\"2012-10-17\",\"Statement\":[{{\"Effect\":\"Allow\",\
         \"Action\":\"ses:SendEmail\",\"Principal\":{{\"AWS\":\"{principal}\"}}}}]}}"
    )
}

/// One row: an identity, the policy names it is given, and the names a case deletes in
/// order — including names nothing was ever stored under.
struct Row {
    case: &'static str,
    identity: &'static str,
    created: &'static [&'static str],
    deleted: &'static [&'static str],
}

/// The rows, spanning the identity forms, the number of policies held, which of them goes,
/// the order of the deletes, a repeated delete and a name nothing stored.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "the only policy of a domain identity",
            identity: "example.com",
            created: &["Authorize"],
            deleted: &["Authorize"],
        },
        Row {
            case: "one of three policies of a subdomain identity",
            identity: "mail.example.net",
            created: &["Alpha", "Beta", "Gamma"],
            deleted: &["Beta"],
        },
        Row {
            case: "every policy of a mailbox identity, last one first",
            identity: "sender@example.org",
            created: &["Alpha", "Beta"],
            deleted: &["Beta", "Alpha"],
        },
        Row {
            case: "a repeated delete of one name",
            identity: "repeat.example",
            created: &["Authorize", "Keep_1"],
            deleted: &["Authorize", "Authorize", "Authorize"],
        },
        Row {
            case: "a name nothing was ever stored under",
            identity: "never.example",
            created: &["Authorize"],
            deleted: &["NeverStored"],
        },
        Row {
            case: "a name nothing stored, then the one that was",
            identity: "mixed-example.com",
            created: &["Authorize"],
            deleted: &["NeverStored", "Authorize"],
        },
    ]
}

#[tokio::test]
async fn the_named_policy_goes_and_the_identity_keeps_the_rest() {
    for row in rows() {
        let ses = Ses::new();
        let case = row.case;
        let identity = row.identity;
        assert_eq!(
            ses.create_identity(identity).await.status,
            200,
            "case {case:?}: creating the identity must answer 200"
        );
        // A neighbour identity, so a delete that reached the wrong record would show.
        assert_eq!(
            ses.create_identity("neighbour.example").await.status,
            200,
            "case {case:?}: creating the neighbour identity must answer 200"
        );
        assert_eq!(
            ses.create_policy("neighbour.example", "Authorize", &policy_for("*"))
                .await
                .status,
            200,
            "case {case:?}: the neighbour's policy must be stored"
        );

        let mut expected: BTreeMap<String, String> = BTreeMap::new();
        for name in row.created {
            let document = policy_for(&format!("arn:aws:iam::000000000000:user/{name}"));
            let created = ses.create_policy(identity, name, &document).await;
            assert_eq!(
                created.status, 200,
                "case {case:?}: creating the policy {name:?} must answer 200, got {} {:?}",
                created.status, created.body
            );
            expected.insert((*name).to_string(), document);
        }

        for name in row.deleted {
            let deleted = ses.delete_policy(identity, name).await;
            assert_eq!(
                (deleted.status, deleted.error_code().as_str()),
                (200, ""),
                "case {case:?}: deleting {name:?} must answer 200, got {} {:?}",
                deleted.status,
                deleted.body
            );
            assert!(
                deleted.body.is_null() || deleted.body == json!({}),
                "case {case:?}: expected an empty response body, got {:?}",
                deleted.body
            );
            expected.remove(*name);

            // What the call left behind, read back through the policy reader and through
            // the store itself: the named policy is gone and every other one stands.
            let reported = ses.get_policies(identity).await;
            assert_eq!(
                reported.status, 200,
                "case {case:?}: reading the policies back must answer 200, got {} {:?}",
                reported.status, reported.body
            );
            assert_eq!(
                reported.policies(),
                expected,
                "case {case:?} (after deleting {name:?}): expected {expected:?}, got {:?}",
                reported.policies()
            );
            assert_eq!(
                ses.stored_policies(identity),
                expected,
                "case {case:?} (after deleting {name:?}): expected the store to hold \
                 {expected:?}, got {:?}",
                ses.stored_policies(identity)
            );
        }

        // No delete touched the neighbour identity.
        assert_eq!(
            ses.stored_policies("neighbour.example")
                .keys()
                .cloned()
                .collect::<Vec<String>>(),
            vec!["Authorize".to_string()],
            "case {case:?}: expected the neighbour identity to keep its policy, got {:?}",
            ses.stored_policies("neighbour.example")
        );
    }
}

#[tokio::test]
async fn a_delete_the_service_cannot_serve_is_refused_and_removes_nothing() {
    let ses = Ses::new();
    assert_eq!(
        ses.create_identity("held.example").await.status,
        200,
        "the identity the refusals are measured against must be created"
    );
    assert_eq!(
        ses.create_policy("held.example", "Authorize", &policy_for("*"))
            .await
            .status,
        200,
        "the policy the refusals must not remove has to be stored"
    );

    // The identity half of the rule: every form of name the account holds no identity
    // for — including a subdomain of a domain it does hold, and a mailbox at it, each of
    // which is a different identity.
    for identity in [
        "absent.example",
        "nobody@example.net",
        "mail.held.example",
        "sender@held.example",
    ] {
        let refused = ses.delete_policy(identity, "Authorize").await;
        assert_eq!(
            (refused.status, refused.error_code().as_str()),
            (404, "NotFoundException"),
            "case {identity:?}: expected 404 NotFoundException, got {} {:?}",
            refused.status,
            refused.body
        );
        assert_eq!(
            refused.message(),
            email_identity_not_found(identity),
            "case {identity:?}: expected {:?}, got {:?}",
            email_identity_not_found(identity),
            refused.message()
        );
    }

    // The policy-name half: the name's documented character set, which the model does
    // not carry, so a name outside it reaches the handler. The rows span characters the
    // rule does not admit, at the start, inside and at the end of the name.
    for name in [".Authorize", "Auth+orize", "Authorize!", "polic.y"] {
        let refused = ses.delete_policy("held.example", name).await;
        assert_eq!(
            (refused.status, refused.error_code().as_str()),
            (400, "BadRequestException"),
            "case {name:?}: expected 400 BadRequestException, got {} {:?}",
            refused.status,
            refused.body
        );
        assert_eq!(
            refused.message(),
            format!(
                "The policy name {name} can only include alphanumeric characters, dashes, \
                 and underscores."
            ),
            "case {name:?}: expected the policy-name sentence, got {:?}",
            refused.message()
        );
    }

    // Nothing above removed the policy the held identity carries.
    assert_eq!(
        ses.get_policies("held.example").await.policies(),
        BTreeMap::from([("Authorize".to_string(), policy_for("*"))]),
        "case after the refusals: expected the held identity to keep its policy, got {:?}",
        ses.get_policies("held.example").await.policies()
    );
}
