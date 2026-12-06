// SPDX-License-Identifier: CC0-1.0

//! How an update STATES a custom authorizer's token signing public keys, end to end over
//! HTTP through the router this service mounts in production.
//!
//! The rule under test: `UpdateAuthorizer` is a partial update — every body member is
//! optional (`smithy_query(query="operation",operation="UpdateAuthorizer")`) and the call
//! "Updates an authorizer" — and `tokenSigningPublicKeys` is a `PublicKeyMap`, a map of
//! `KeyName` to the key a signature made with it is verified against, so an update states
//! that register KEY BY KEY: a name the request carries is added to the stored register, or
//! replaces the key already held under it, and a name the request does not carry keeps its
//! key. That is what the member exists for — a service rotating one signing key publishes
//! the new key beside the old one while its fleet moves over — and it is what
//! `DescribeAuthorizer` reads back afterwards.
//!
//! The register is still bounded (`state::MAX_TOKEN_SIGNING_PUBLIC_KEYS`), so the same
//! ceiling is weighed on the register the merge would LEAVE: an update whose keys would
//! push the stored register past it is refused `InvalidRequestException` (HTTP 400) with
//! the ceiling sentence and writes nothing at all — not even the other members it carried.
//!
//! The table spans what the rule generalises over: whether the stated name is one the
//! register already holds, a new name, or a mix of both; how many names the register held
//! and how many the update states; whether the update also carries other members; and an
//! authorizer that registered no key at all. The recorded case — two keys registered, one
//! of them stated again, both read back — is one row among them.
//!
//! Every case drives the real wire path: a restJson1 request signed for the `iot` signing
//! name, dispatched through `MultiServiceRouter`, so what is asserted is what an AWS SDK
//! client sees.

use std::sync::Arc;

use serde_json::{json, Map, Value};
use service_com_amazonaws_iot_awsiotservice::state::MAX_TOKEN_SIGNING_PUBLIC_KEYS;
use service_com_amazonaws_iot_awsiotservice::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The region every call here is signed for.
const REGION: &str = "us-east-1";

/// The body member carrying the signing-key register.
const SIGNING_KEYS: &str = "tokenSigningPublicKeys";

/// A SigV4 `Authorization` header whose credential scope names the `iot` signing name: the
/// scope is how the router picks the claiming service. The signature itself is never
/// checked — the harness turns request authentication off, exactly as an unauthenticated
/// emulator runs.
fn signed_for_iot() -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDTESTIOT/20260101/{REGION}/iot/aws4_request, \
         SignedHeaders=host;x-amz-date, Signature=0000"
    )
}

/// One response, reduced to what a client branches on.
#[derive(Debug)]
struct Reply {
    status: u16,
    error_code: Option<String>,
    body: Value,
}

impl Reply {
    /// The modelled error shape the refusal names, taken from `x-amzn-errortype` (which
    /// this protocol renders as `<Shape>:<documentation uri>`).
    fn code(&self) -> &str {
        self.error_code
            .as_deref()
            .unwrap_or_default()
            .split(':')
            .next()
            .unwrap_or_default()
    }

    /// The error message the refusal carries, or the empty string when there is none.
    fn message(&self) -> String {
        self.body
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    }

    /// The signing-key register the reported `AuthorizerDescription` carries, or `None`
    /// when it reports no such member at all.
    fn register(&self) -> Option<&Map<String, Value>> {
        self.body
            .get("authorizerDescription")?
            .get(SIGNING_KEYS)?
            .as_object()
    }

    /// A member of the reported `AuthorizerDescription`.
    fn member(&self, name: &str) -> Option<&Value> {
        self.body.get("authorizerDescription")?.get(name)
    }
}

/// The emulator under test: ONE shared engine with the IoT service mounted on it.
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

    async fn call(&self, method: &str, path: &str, body: Option<&Value>) -> Reply {
        let payload = body.map_or_else(Vec::new, |value| {
            serde_json::to_vec(value).expect("a request body serializes")
        });
        let request = http::Request::builder()
            .method(method)
            .uri(format!("https://iot.{REGION}.amazonaws.com{path}"))
            .header("authorization", signed_for_iot())
            .header("content-type", "application/json")
            .body(bytes::Bytes::from(payload))
            .expect("a well-formed request");

        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let error_code = response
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
            error_code,
            body,
        }
    }

    async fn create(&self, name: &str, body: &Value) -> Reply {
        self.call("POST", &format!("/authorizer/{name}"), Some(body))
            .await
    }

    async fn update(&self, name: &str, body: &Value) -> Reply {
        self.call("PUT", &format!("/authorizer/{name}"), Some(body))
            .await
    }

    async fn describe(&self, name: &str) -> Reply {
        self.call("GET", &format!("/authorizer/{name}"), None).await
    }
}

/// The function ARN every create here authorizes with.
fn function_arn(name: &str) -> String {
    format!("arn:aws:lambda:{REGION}:000000000000:function:{name}")
}

/// A register built from `(KeyName, key)` pairs, each value a PEM block of its own — the
/// form `KeyValue` carries.
fn register(entries: &[(&str, &str)]) -> Value {
    let keys: Map<String, Value> = entries
        .iter()
        .map(|(name, body)| {
            (
                (*name).to_string(),
                json!(format!(
                    "-----BEGIN PUBLIC KEY-----\n{body}\n-----END PUBLIC KEY-----"
                )),
            )
        })
        .collect();
    Value::Object(keys)
}

/// The sentence a write whose register would hold more keys than the ceiling admits is
/// refused with on the UPDATE path, written out here rather than taken from the crate. The
/// update states the NUMBER of keys the authorizer may stand at, naming both ends of the
/// range in one sentence.
fn too_many_refusal(name: &str) -> String {
    format!(
        "Number of signing keys for authorizer {name} must neither be zero nor greater than \
         {MAX_TOKEN_SIGNING_PUBLIC_KEYS}"
    )
}

/// One row: what the create registers, what the update states, and the register the reader
/// must report afterwards.
struct Row {
    case: &'static str,
    created: &'static [(&'static str, &'static str)],
    update: Value,
    expected: &'static [(&'static str, &'static str)],
}

/// The rows the merge rule generalises over: which of the stored names the update states,
/// how many names each side carries, whether the update carries other members beside the
/// register, and the authorizer that registered no key at all.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "one of two registered keys stated again: both are kept",
            created: &[("ROTATION_ALPHA", "alpha"), ("ROTATION_BETA", "beta")],
            update: json!({ SIGNING_KEYS: register(&[("ROTATION_BETA", "beta")]) }),
            expected: &[("ROTATION_ALPHA", "alpha"), ("ROTATION_BETA", "beta")],
        },
        Row {
            case: "a registered key stated with a NEW value: the value is replaced",
            created: &[("ROTATION_ALPHA", "alpha"), ("ROTATION_BETA", "beta")],
            update: json!({ SIGNING_KEYS: register(&[("ROTATION_BETA", "beta-rotated")]) }),
            expected: &[("ROTATION_ALPHA", "alpha"), ("ROTATION_BETA", "beta-rotated")],
        },
        Row {
            case: "a name the register does not hold: the new key is added beside the old",
            created: &[("ROTATION_ALPHA", "alpha")],
            update: json!({ SIGNING_KEYS: register(&[("ROTATION_GAMMA", "gamma")]) }),
            expected: &[("ROTATION_ALPHA", "alpha"), ("ROTATION_GAMMA", "gamma")],
        },
        Row {
            case: "both names stated at once, one of them with a new value",
            created: &[("ROTATION_ALPHA", "alpha"), ("ROTATION_BETA", "beta")],
            update: json!({
                SIGNING_KEYS: register(&[
                    ("ROTATION_ALPHA", "alpha"),
                    ("ROTATION_BETA", "beta-rotated"),
                ]),
            }),
            expected: &[("ROTATION_ALPHA", "alpha"), ("ROTATION_BETA", "beta-rotated")],
        },
        Row {
            case: "a register stated beside other members",
            created: &[("ROTATION_ALPHA", "alpha")],
            update: json!({
                "status": "ACTIVE",
                "tokenKeyName": "X-Amz-Custom-Token",
                SIGNING_KEYS: register(&[("ROTATION_GAMMA", "gamma")]),
            }),
            expected: &[("ROTATION_ALPHA", "alpha"), ("ROTATION_GAMMA", "gamma")],
        },
        Row {
            case: "an authorizer that registered no key at all",
            created: &[],
            update: json!({ SIGNING_KEYS: register(&[("ROTATION_GAMMA", "gamma")]) }),
            expected: &[("ROTATION_GAMMA", "gamma")],
        },
    ]
}

/// RULE: an update writes the signing keys it names into the stored register and leaves
/// every name it does not state holding the key it already held.
#[tokio::test]
async fn an_update_writes_the_keys_it_names_and_keeps_the_rest() {
    let emulator = Emulator::new();

    for (index, row) in rows().into_iter().enumerate() {
        let Row {
            case,
            created,
            update,
            expected,
        } = row;
        let name = format!("merge_authorizer_{index}");
        let mut create = json!({ "authorizerFunctionArn": function_arn(&name) });
        if created.is_empty() {
            // An authorizer with no register is created with signature validation off:
            // a create stating an EMPTY map is a different request, and a refused one.
            create["signingDisabled"] = json!(true);
        } else {
            create[SIGNING_KEYS] = register(created);
        }
        let creation = emulator.create(&name, &create).await;
        assert_eq!(
            creation.status, 200,
            "case {case:?}: the authorizer to update must be created, got {creation:?}"
        );

        let updated = emulator.update(&name, &update).await;
        assert_eq!(
            updated.status, 200,
            "case {case:?}: expected HTTP 200 from UpdateAuthorizer, got {updated:?}"
        );

        let read = emulator.describe(&name).await;
        let want = register(expected);
        assert_eq!(
            read.member(SIGNING_KEYS),
            Some(&want),
            "case {case:?}: expected the register to read back as {want}, got {read:?}"
        );
        // The merge is a property of the RECORD, not of this one reply: a second read
        // reports the same register, and the members the update stated beside it are
        // applied as well.
        let again = emulator.describe(&name).await;
        assert_eq!(
            again.member(SIGNING_KEYS),
            Some(&want),
            "case {case:?}: expected the stored register to be stable across reads, got \
             {again:?}"
        );
        for (member, stated) in update.as_object().expect("the update body is an object") {
            if member == SIGNING_KEYS {
                continue;
            }
            assert_eq!(
                read.member(member),
                Some(stated),
                "case {case:?}: expected {member} to read back as {stated}, got {read:?}"
            );
        }
    }
}

/// One ceiling row: the keys the register already holds, the keys the update states, and
/// whether the register the merge would leave is one the ceiling admits.
struct CeilingCase {
    case: &'static str,
    held: &'static [(&'static str, &'static str)],
    stated: &'static [(&'static str, &'static str)],
    accepted: bool,
}

/// RULE: the ceiling is weighed on the register the merge would LEAVE, and an update it
/// refuses writes nothing — neither a key nor any other member the request carried.
#[tokio::test]
async fn an_update_whose_merge_would_pass_the_ceiling_is_refused_and_writes_nothing() {
    let emulator = Emulator::new();

    // Rows: how many keys the register already holds against how many NEW names the update
    // states, at the ceiling and past it.
    let cases: Vec<CeilingCase> = vec![
        CeilingCase {
            case: "one held, one new name: the merge sits at the ceiling",
            held: &[("HELD_ONE", "one")],
            stated: &[("NEW_ONE", "two")],
            accepted: true,
        },
        CeilingCase {
            case: "one held, two new names: the merge would pass the ceiling",
            held: &[("HELD_ONE", "one")],
            stated: &[("NEW_ONE", "two"), ("NEW_TWO", "three")],
            accepted: false,
        },
        CeilingCase {
            case: "two held, one new name: the merge would pass the ceiling",
            held: &[("HELD_ONE", "one"), ("HELD_TWO", "two")],
            stated: &[("NEW_ONE", "three")],
            accepted: false,
        },
        CeilingCase {
            case: "two held, both stated again: the merge stays at the ceiling",
            held: &[("HELD_ONE", "one"), ("HELD_TWO", "two")],
            stated: &[("HELD_ONE", "one-rotated"), ("HELD_TWO", "two-rotated")],
            accepted: true,
        },
    ];

    for (index, row) in cases.into_iter().enumerate() {
        let CeilingCase {
            case,
            held,
            stated,
            accepted,
        } = row;
        let name = format!("ceiling_authorizer_{index}");
        let creation = emulator
            .create(
                &name,
                &json!({
                    "authorizerFunctionArn": function_arn(&name),
                    SIGNING_KEYS: register(held),
                }),
            )
            .await;
        assert_eq!(
            creation.status, 200,
            "case {case:?}: the authorizer to update must be created, got {creation:?}"
        );

        let updated = emulator
            .update(
                &name,
                &json!({ "status": "ACTIVE", SIGNING_KEYS: register(stated) }),
            )
            .await;

        if accepted {
            assert_eq!(
                updated.status, 200,
                "case {case:?}: a merge inside the ceiling must be accepted, got {updated:?}"
            );
            continue;
        }

        assert_eq!(
            (updated.status, updated.code(), updated.message().as_str()),
            (400, "InvalidRequestException", too_many_refusal(&name).as_str()),
            "case {case:?}: expected the keys-ceiling refusal, got {updated:?}"
        );
        // Nothing of the refused update was written: not a key, and not the status it
        // also carried.
        let read = emulator.describe(&name).await;
        let want = register(held);
        assert_eq!(
            read.member(SIGNING_KEYS),
            Some(&want),
            "case {case:?}: expected the refused update to leave the register as it was, got \
             {read:?}"
        );
        assert_eq!(
            read.member("status").and_then(Value::as_str),
            Some("INACTIVE"),
            "case {case:?}: expected the refused update to leave the status as the create \
             resolved it, got {read:?}"
        );
        assert_eq!(
            read.register().map(Map::len),
            Some(held.len()),
            "case {case:?}: expected {} registered keys, got {read:?}",
            held.len()
        );
    }
}
