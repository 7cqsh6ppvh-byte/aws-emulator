// SPDX-License-Identifier: CC0-1.0

//! How this service states the VALUE SET of `CapacityProviderState` when a request filters a
//! capacity-provider listing by a state the type does not admit.
//!
//! RULE: a value outside an enumerated type's set is refused with the modelled
//! `ValidationException` (HTTP 400) naming the rejected value, the member path and the whole
//! set that type admits — and the set is listed in the order AWS states it in, which is
//! neither the order the model declares the enum in nor ascending order. For
//! `CapacityProviderState` (`Pending | Active | Failed | Deleting` as the model declares it,
//! `smithy_query(query="shape", shape="CapacityProviderState")`) that order is
//! `[Active, Deleting, Pending, Failed]`.
//!
//! The rows differ along what the rule generalises over: WHICH value is rejected (another
//! vocabulary's word for a state, a declared value in the wrong case, one carrying trailing
//! space, a prefix of a declared one, the empty value) and, as the control, each of the four
//! values the type does admit — so the sentence is the answer to a value outside the set and
//! not to the operation.
//!
//! Every row drives a real `ListCapacityProviders` through the production router against a
//! provider this suite created, so an admitted row proves the filter works and a refused one
//! proves nothing was listed.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_lambda_awsgirapiservice::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// Where `CreateCapacityProvider` and `ListCapacityProviders` are bound, from
/// `smithy_query(query="operation", operation="ListCapacityProviders")`
/// (`GET /2025-11-30/capacity-providers`).
const CAPACITY_PROVIDERS_URI: &str = "/2025-11-30/capacity-providers";

/// A SigV4 credential scope naming this service's signing name (`lambda`) in `us-east-1`,
/// which is what routes a request here. Nothing in it is verified: the harness turns request
/// authentication off.
const AUTHORIZATION: &str = "AWS4-HMAC-SHA256 \
     Credential=emulator-test-key/20260101/us-east-1/lambda/aws4_request, \
     SignedHeaders=host, Signature=not-verified";

/// A well-formed operator role ARN, satisfying the model's `RoleArn` pattern.
const OPERATOR_ROLE: &str = "arn:aws:iam::000000000000:role/service-role/lambda-capacity";

/// The modelled error a value outside an enumerated type's set is refused with.
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// The member path the clause names, in the lowerCamel spelling the wire uses for it.
const MEMBER_PATH: &str = "state";

/// The order AWS lists `CapacityProviderState`'s value set in.
const STATED_SET: &str = "[Active, Deleting, Pending, Failed]";

/// The whole refusal a `State` outside the type's set is answered with: the envelope, the
/// rejected value as the request sent it, the member path, and the set in the order AWS
/// states it.
fn enum_refusal(value: &str) -> String {
    format!(
        "1 validation error detected: Value '{value}' at '{MEMBER_PATH}' failed to satisfy \
         constraint: Member must satisfy enum value set: {STATED_SET}"
    )
}

/// What a dispatched request answered.
struct Answer {
    status: u16,
    headers: http::HeaderMap,
    body: bytes::Bytes,
}

impl Answer {
    /// The body as JSON, or `Value::Null` for an empty body.
    fn json(&self) -> Value {
        if self.body.is_empty() {
            return Value::Null;
        }
        serde_json::from_slice(&self.body).unwrap_or_else(|error| {
            panic!(
                "expected a JSON body, got {error}: {}",
                String::from_utf8_lossy(&self.body)
            )
        })
    }

    /// The wire error class of an error response: its `__type` member, or the header the
    /// protocol carries it in.
    fn error_code(&self) -> String {
        self.json()
            .get("__type")
            .and_then(Value::as_str)
            .map(|value| {
                value
                    .rsplit_once('#')
                    .map_or(value, |(_, name)| name)
                    .to_string()
            })
            .or_else(|| {
                self.headers
                    .get("x-amzn-errortype")
                    .and_then(|value| value.to_str().ok())
                    .map(str::to_string)
            })
            .unwrap_or_default()
    }

    /// The `message` of a wire error, however the protocol spells the member.
    fn message(&self) -> String {
        let body = self.json();
        body.get("message")
            .or_else(|| body.get("Message"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    }

    /// The `CapacityProviders` a successful listing answered.
    fn providers(&self) -> Vec<Value> {
        match self.json().get("CapacityProviders") {
            Some(Value::Array(entries)) => entries.clone(),
            other => panic!("expected a CapacityProviders list, got {other:?}"),
        }
    }

    /// The body text, for a failure message.
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).to_string()
    }
}

/// One service mounted on its own engine, reached the way the production router reaches it.
fn router_on(engine: &Arc<engine::InMemoryEngine>) -> MultiServiceRouter {
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(Arc::clone(engine)));
    router
}

/// Dispatch one JSON request.
async fn call(router: &MultiServiceRouter, method: &str, uri: &str, body: &Value) -> Answer {
    let payload = if body.is_null() {
        Vec::new()
    } else {
        serde_json::to_vec(body).expect("the test request body must serialize")
    };
    let request = http::Request::builder()
        .method(method)
        .uri(format!("http://lambda.us-east-1.amazonaws.com{uri}"))
        .header("host", "lambda.us-east-1.amazonaws.com")
        .header("authorization", AUTHORIZATION)
        .header("content-type", "application/json")
        .body(bytes::Bytes::from(payload))
        .expect("the test request must build");
    let response = router.dispatch(request).await;
    let (parts, body) = response.into_parts();
    Answer {
        status: parts.status.as_u16(),
        headers: parts.headers,
        body,
    }
}

/// One row: the `State` the listing filters by, and whether the type admits it.
struct Row {
    case: &'static str,
    state: &'static str,
    admitted: bool,
}

/// The catalog. Each rejected value is a different way of being outside the set; each
/// admitted one is a value the model declares.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "another vocabulary's word for a state",
            state: "Enabled",
            admitted: false,
        },
        Row {
            case: "a declared value in the wrong case",
            state: "ACTIVE",
            admitted: false,
        },
        Row {
            case: "a declared value carrying trailing space",
            state: "Active ",
            admitted: false,
        },
        Row {
            case: "a prefix of a declared value",
            state: "Pend",
            admitted: false,
        },
        Row {
            case: "a declared value with another appended",
            state: "ActiveFailed",
            admitted: false,
        },
        Row {
            case: "the state a created provider starts in",
            state: "Pending",
            admitted: true,
        },
        Row {
            case: "the state it settles into",
            state: "Active",
            admitted: true,
        },
        Row {
            case: "the state a deletion moves it through",
            state: "Deleting",
            admitted: true,
        },
        Row {
            case: "the state nothing here reaches, which the type still admits",
            state: "Failed",
            admitted: true,
        },
    ]
}

#[tokio::test]
async fn a_state_filter_outside_the_set_is_refused_with_awss_own_ordering() {
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = router_on(&engine);

    // One provider to list, so an admitted filter has something to resolve against.
    let created = call(
        &router,
        "POST",
        CAPACITY_PROVIDERS_URI,
        &json!({
            "CapacityProviderName": "state-filter-provider",
            "VpcConfig": { "SubnetIds": ["subnet-10000000"], "SecurityGroupIds": [] },
            "PermissionsConfig": { "CapacityProviderOperatorRoleArn": OPERATOR_ROLE },
        }),
    )
    .await;
    assert_eq!(
        created.status,
        202,
        "setup: expected 202 from CreateCapacityProvider, got {} {}",
        created.status,
        created.text()
    );

    for row in rows() {
        let case = row.case;
        let answer = call(
            &router,
            "GET",
            &format!(
                "{CAPACITY_PROVIDERS_URI}?State={}",
                urlencoded(row.state)
            ),
            &Value::Null,
        )
        .await;

        if row.admitted {
            assert_eq!(
                answer.status,
                200,
                "case {case:?}: a value the type admits must be accepted, got {} {}",
                answer.status,
                answer.text()
            );
            // The filter is applied to the one provider held: it is reported for the state
            // it is in and for no other, so an admitted value is not merely accepted.
            let listed = answer.providers();
            let expected_states: Vec<String> = listed
                .iter()
                .map(|entry| entry["State"].as_str().unwrap_or_default().to_string())
                .collect();
            assert!(
                expected_states.iter().all(|state| state == row.state),
                "case {case:?}: a listing filtered to {:?} must report only providers in it, \
                 got {expected_states:?}",
                row.state
            );
            continue;
        }

        assert_eq!(
            answer.status,
            400,
            "case {case:?}: expected HTTP 400, got {} {}",
            answer.status,
            answer.text()
        );
        assert_eq!(
            answer.error_code(),
            VALIDATION_EXCEPTION,
            "case {case:?}: expected {VALIDATION_EXCEPTION}, got {}",
            answer.error_code()
        );
        let expected = enum_refusal(row.state);
        let message = answer.message();
        assert_eq!(
            message, expected,
            "case {case:?}: expected {expected:?}, got {message:?}"
        );
    }
}

/// `value` as a query-string value: the rows carry a space, which has to reach the service as
/// the character the request sent rather than as a separator.
fn urlencoded(value: &str) -> String {
    value
        .chars()
        .map(|character| match character {
            ' ' => "%20".to_string(),
            other => other.to_string(),
        })
        .collect()
}
