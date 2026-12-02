// SPDX-License-Identifier: CC0-1.0

//! The WHOLE sentence `GetThingConnectivityData` is refused with while the account's thing
//! index carries no connectivity data, end to end over HTTP.
//!
//! The rule: a connectivity read of an account whose thing index does not index connectivity
//! is refused with HTTP 400 `InvalidRequestException` and that error class's complete fixed
//! text — connectivity indexing is not enabled on the index, so the caller is to update the
//! indexing configuration AND wait for the index to become active — with the index the read is
//! served from as its one variable part, taken from this service's state. The second half of
//! the instruction is what distinguishes this refusal from `IndexNotReadyException`: turning
//! the mode on is not enough while the re-index it starts is unfinished.
//!
//! The rows span what the rule generalises over rather than one recorded request: every way an
//! account's configuration leaves the connectivity section out (never configured, the thing
//! index off, connectivity indexing explicitly off beside each thing-index mode that is on,
//! and a configuration stating no connectivity mode at all), both positions the build of the
//! thing index can be in when the read is made (settled and still running), and a thing name
//! the registry holds beside one it does not — the precondition is the ACCOUNT's, so none of
//! them changes the sentence.
//!
//! Which of the operation's two 400s a given account gets, and that the read is served once
//! the configuration is on and its build is due, is `thing_connectivity_data.rs`'s subject;
//! this suite is about the TEXT of the configuration refusal alone.

use std::sync::Arc;
use std::time::SystemTime;

use serde_json::{json, Value};
use service_com_amazonaws_iot_awsiotservice::state::{
    ComAmazonawsIotAwsiotserviceState, INDEX_BUILD_SPAN, THING_INDEX_NAME,
};
use service_com_amazonaws_iot_awsiotservice::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The region this suite signs for. Connectivity indexing is account-wide, so no assertion
/// depends on it.
const REGION: &str = "ap-south-1";

/// One emulator: the shared engine plus a router with this service mounted.
struct Emulator {
    engine: Arc<engine::InMemoryEngine>,
    router: MultiServiceRouter,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        router.set_request_authentication(false);
        router.register_service(EmulatedService::new(Arc::clone(&engine)));
        Self { engine, router }
    }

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
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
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
        Reply {
            status,
            error_code,
            body,
        }
    }

    /// `POST /things/{thingName}` — registering a thing is what puts a document in the index
    /// a connectivity read is served from.
    async fn create_thing(&self, thing_name: &str) {
        let created = self
            .call("POST", &format!("/things/{thing_name}"), Some(&json!({})))
            .await;
        assert_eq!(
            created.status, 200,
            "setup: CreateThing {thing_name} must answer 200, got {created:?}"
        );
    }

    /// `POST /indexing/config` — record `configuration` as the account's indexing
    /// configuration.
    async fn update_indexing_configuration(&self, case: &str, configuration: &Value) {
        let updated = self
            .call("POST", "/indexing/config", Some(configuration))
            .await;
        assert_eq!(
            updated.status, 200,
            "case {case:?}: UpdateIndexingConfiguration must answer 200, got {updated:?}"
        );
    }

    /// `POST /things/{thingName}/connectivity-data` — the operation under test.
    async fn connectivity(&self, thing_name: &str) -> Reply {
        self.call(
            "POST",
            &format!("/things/{thing_name}/connectivity-data"),
            Some(&json!({ "includeSocketInformation": false })),
        )
        .await
    }

    /// Finish the build the last configuration change owes the thing index, so the index is
    /// the settled one a caller who waited out [`INDEX_BUILD_SPAN`] would find — without the
    /// case waiting for the clock.
    fn settle_the_thing_index(&self) {
        let state = self.engine.state::<ComAmazonawsIotAwsiotserviceState>();
        let mut store = state.lock();
        if let Some(build) = store.index_builds.get_mut(THING_INDEX_NAME) {
            build.active_at = SystemTime::now() - INDEX_BUILD_SPAN;
        }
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
    fn message(&self) -> String {
        self.body
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    }
}

/// One row: an account configuration that leaves the thing index without a connectivity
/// section, and where the build of that index stands when the read is made.
struct Case {
    /// What the row is called in an assertion.
    label: &'static str,
    /// The `UpdateIndexingConfiguration` body, or `None` for an account that has never
    /// configured indexing at all.
    configuration: Option<Value>,
    /// Whether the build the change owes is finished before the read is made.
    settled: bool,
}

/// The whole fixed sentence of this error class, with the index the read is served from
/// substituted — the one variable part.
fn expected_message(index_name: &str) -> String {
    format!(
        "connectivity indexing has not been enabled on {index_name} index. Please update your \
         indexing configuration and wait for the index to become active."
    )
}

/// Every account whose thing index carries no connectivity data is refused the read with the
/// complete sentence, whatever left the section out, wherever the index's build stands and
/// whether or not the thing asked about is registered.
#[tokio::test]
async fn a_connectivity_read_without_connectivity_indexing_states_the_whole_instruction() {
    // `ThingIndexingConfiguration$thingIndexingMode` / `$thingConnectivityIndexingMode`
    // (`smithy_query(query="shape",shape="ThingIndexingConfiguration")`): the thing index is
    // on in REGISTRY and REGISTRY_AND_SHADOW, and the connectivity section is carried only
    // while the connectivity mode is stated and not OFF.
    let cases: &[Case] = &[
        Case {
            label: "an account that has never configured indexing",
            configuration: None,
            settled: true,
        },
        Case {
            label: "a thing index that is off",
            configuration: Some(json!({
                "thingIndexingConfiguration": { "thingIndexingMode": "OFF" }
            })),
            settled: true,
        },
        Case {
            label: "a registry index with connectivity indexing off, settled",
            configuration: Some(json!({
                "thingIndexingConfiguration": {
                    "thingIndexingMode": "REGISTRY",
                    "thingConnectivityIndexingMode": "OFF",
                }
            })),
            settled: true,
        },
        Case {
            label: "a registry-and-shadow index with connectivity indexing off, settled",
            configuration: Some(json!({
                "thingIndexingConfiguration": {
                    "thingIndexingMode": "REGISTRY_AND_SHADOW",
                    "thingConnectivityIndexingMode": "OFF",
                }
            })),
            settled: true,
        },
        Case {
            label: "an index stating no connectivity mode at all",
            configuration: Some(json!({
                "thingIndexingConfiguration": { "thingIndexingMode": "REGISTRY" }
            })),
            settled: true,
        },
        Case {
            label: "connectivity indexing off while the index is still being built",
            configuration: Some(json!({
                "thingIndexingConfiguration": {
                    "thingIndexingMode": "REGISTRY",
                    "thingConnectivityIndexingMode": "OFF",
                }
            })),
            settled: false,
        },
    ];

    let registered = "connectivity-gated-thing";
    let expected = expected_message(THING_INDEX_NAME);

    for case in cases {
        let emulator = Emulator::new();
        emulator.create_thing(registered).await;
        if let Some(configuration) = &case.configuration {
            emulator
                .update_indexing_configuration(case.label, configuration)
                .await;
        }
        if case.settled {
            emulator.settle_the_thing_index();
        }

        // The precondition is the ACCOUNT's configuration, so it holds for a thing the
        // registry does hold and for a name it does not alike.
        for thing_name in [registered, "never-registered-thing"] {
            let refused = emulator.connectivity(thing_name).await;
            assert_eq!(
                refused.status, 400,
                "case {:?} ({thing_name}): expected 400, got {refused:?}",
                case.label
            );
            assert_eq!(
                refused.error_code.as_deref(),
                Some("InvalidRequestException"),
                "case {:?} ({thing_name}): expected InvalidRequestException, got {refused:?}",
                case.label
            );
            assert_eq!(
                refused.message(),
                expected,
                "case {:?} ({thing_name}): expected {expected:?}, got {:?}",
                case.label,
                refused.message()
            );
        }
    }
}
