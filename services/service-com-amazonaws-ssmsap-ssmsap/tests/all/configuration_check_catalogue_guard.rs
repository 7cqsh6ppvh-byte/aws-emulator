// SPDX-License-Identifier: CC0-1.0

//! The catalogue re-check `StartConfigurationChecks` makes on the checks a request names,
//! driven at the HANDLER rather than at the request boundary.
//!
//! RULE under test: before this service files a record carrying a value a modelled enum
//! member supplied, the handler re-states that value against the model's own catalogue for
//! the member and refuses anything outside it with `ValidationException` (HTTP 400), worded
//! the one way this service words an off-catalogue value — so no record is filed carrying a
//! value the API does not define — while every value the catalogue holds is served and read
//! back out of what the call persisted.
//!
//! `ConfigurationCheckIds` is a list of an ENUM in the model
//! (`smithy_query(query="shape", shape="ConfigurationCheckType")`), so the framework's
//! boundary walk refuses an off-catalogue element before `handle` ever runs and MASKS the
//! handler's own check over the wire: a suite that drives the router can only ever see the
//! boundary's 400. This suite therefore calls the handler the way the framework calls it
//! once that walk has passed — the typed input, the request parts of a signed call, the
//! service identity and the in-process callback — over the SAME engine the router serves, so
//! what it pins is the handler holding the line, with the records it files (or does not)
//! read back over the wire.
//!
//! The rows span what the rule generalises over: the form of the off-catalogue value (one no
//! catalogue of this service holds, the empty value, a catalogued value in the wrong case
//! since catalogue values are case-sensitive, and the whole catalogue sent as one value), its
//! position among entries the catalogue does hold (alone, repeated, and at each position of
//! the catalogue), and — on the accepting side — every shape the member can take (absent,
//! empty, one value, one value named twice, every value the catalogue holds).

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use service_com_amazonaws_ssmsap_ssmsap::ops::start_configuration_checks::{
    StartConfigurationChecks, StartConfigurationChecksError, StartConfigurationChecksErrorModeled,
};
use service_com_amazonaws_ssmsap_ssmsap::ops::types::{
    StartConfigurationChecksInput, StartConfigurationChecksOutput, CONFIGURATION_CHECK_TYPE_VALUES,
};
use service_com_amazonaws_ssmsap_ssmsap::scaffolded::Scaffolded;
use service_com_amazonaws_ssmsap_ssmsap::EmulatedService;
use smithy_server_runtime::{
    EmbeddedEmulator, MultiServiceRouter, Operation, OperationContext, OperationError, Service,
    ServiceIdentity,
};

use crate::application_lifecycle::{dispatch, valid_registration, Reply, REGION};
use crate::validation_message_rendering::VALIDATION_EXCEPTION;

/// A value no catalogue of this service holds.
const UNCATALOGUED: &str = "NotACatalogueValue";

/// The `ApplicationStatus` a settled registration reports
/// (`smithy_query(query="shape", shape="ApplicationStatus")`).
const ACTIVATED: &str = "ACTIVATED";

/// How long a poll for the status the clock owes a fresh registration may go on before the
/// case fails. Generous by design: the loop waits for the CONDITION, so a slow host costs it
/// another turn rather than the case, and only a store that never settles runs it out.
const POLL_DEADLINE: Duration = Duration::from_secs(60);

/// How long the poll loop pauses between looks.
const POLL_PAUSE: Duration = Duration::from_millis(50);

/// The emulator under test: one engine, one mounted service, one router — plus the two seams
/// this suite needs beyond the wire. The engine is the one the mounted service was built
/// from, so the operation is constructed exactly as the generated service constructs it, and
/// the identity is the one the framework hands a handler.
struct Harness {
    router: MultiServiceRouter,
    engine: Arc<engine::InMemoryEngine>,
    identity: ServiceIdentity,
}

impl Harness {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let service = EmulatedService::new(engine.clone());
        let identity = service.definition().identity().clone();
        let mut router = MultiServiceRouter::new();
        router.register_service(service);
        Self {
            router,
            engine,
            identity,
        }
    }

    /// Dispatch one request over the real router, signed for [`REGION`].
    async fn send(&self, path: &str, body: Value) -> Reply {
        dispatch(&self.router, "POST", REGION, path, Some(body)).await
    }

    /// Call `StartConfigurationChecks` the way the framework calls it once the boundary walk
    /// has passed: the deserialized input, the parts of a call signed for [`REGION`] (whose
    /// credential scope is what names the Region the handler serves), this service's identity
    /// and the in-process callback into the emulator the handler runs within.
    async fn start(
        &self,
        application_id: &str,
        configuration_check_ids: Option<Vec<String>>,
    ) -> Result<StartConfigurationChecksOutput, StartConfigurationChecksError> {
        let parts = request_parts();
        let callback = EmbeddedEmulator::from_router(self.router.clone());
        let ctx = OperationContext::new(&parts, &self.identity, callback);
        let input = StartConfigurationChecksInput {
            application_id: application_id.to_string(),
            configuration_check_ids,
        };
        StartConfigurationChecks::new(self.engine.clone())
            .handle(input, &ctx)
            .await
    }

    /// Register one minimal HANA application per id, then look at `GetApplication` until each
    /// reports the status its registration owes it — so every check below is started against
    /// an application that is up and owed nothing.
    ///
    /// The emulator never sleeps: a change the clock owes is materialised by the first request
    /// at or after its due instant, so this looks AGAIN rather than waiting a fixed time, and
    /// fails only if the status never arrives. The registrations are all sent first, so the
    /// clock owes them together.
    async fn register_settled(&self, ids: &[String]) {
        for id in ids {
            let reply = self
                .send("/register-application", valid_registration(id, "HANA"))
                .await;
            assert_eq!(
                reply.status, 200,
                "case {id:?}: expected 200 from RegisterApplication, got {reply:?}"
            );
        }
        for id in ids {
            let started_at = Instant::now();
            loop {
                let reply = self
                    .send("/get-application", json!({"ApplicationId": id}))
                    .await;
                if reply.status == 200 && reply.app_str("Status") == ACTIVATED {
                    break;
                }
                assert!(
                    started_at.elapsed() < POLL_DEADLINE,
                    "case {id:?}: expected {id:?} to report Status {ACTIVATED}, got {reply:?}"
                );
                tokio::time::sleep(POLL_PAUSE).await;
            }
        }
    }

    /// The `ConfigurationCheckId` of every run `ListConfigurationCheckOperations` reports for
    /// `application_id`, asserting the listing itself was served.
    async fn listed_check_ids(&self, case: &str, application_id: &str) -> Vec<String> {
        let reply = self
            .send(
                "/list-configuration-check-operations",
                json!({"ApplicationId": application_id}),
            )
            .await;
        assert_eq!(
            reply.status, 200,
            "case {case:?}: expected 200 from ListConfigurationCheckOperations, got {reply:?}"
        );
        let mut ids: Vec<String> = reply
            .member("ConfigurationCheckOperations")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .map(|item| {
                        item.get("ConfigurationCheckId")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_string()
                    })
                    .collect()
            })
            .unwrap_or_default();
        ids.sort();
        ids
    }
}

/// The parts a `POST /start-configuration-checks` signed for [`REGION`] arrives with. The
/// SigV4 credential scope is what names the Region the call is served at, exactly as the
/// harness that drives the wire builds it; signatures are not verified unless the process
/// turns authentication on.
fn request_parts() -> http::request::Parts {
    let request = http::Request::builder()
        .method("POST")
        .uri(format!(
            "https://ssm-sap.{REGION}.amazonaws.com/start-configuration-checks"
        ))
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/ssm-sap/aws4_request, SignedHeaders=host, Signature=0000"
            ),
        )
        .header("content-type", "application/json")
        .body(())
        .expect("a well-formed request");
    request.into_parts().0
}

/// Every check the model's catalogue holds, read off this crate's constant for the model's
/// own enum rather than written out here, so a value added to the enum is exercised instead
/// of going untested.
fn catalogue() -> Vec<String> {
    CONFIGURATION_CHECK_TYPE_VALUES
        .iter()
        .map(|check| (*check).to_string())
        .collect()
}

/// The sentence this service refuses an off-catalogue `ConfigurationCheckIds` entry with.
fn expected_refusal(value: &str) -> String {
    format!(
        "ConfigurationCheckIds must be one of {}, but was {value}",
        CONFIGURATION_CHECK_TYPE_VALUES.join(", ")
    )
}

/// The forms an entry outside the catalogue takes: a value no catalogue of this service
/// holds, the empty value, the catalogue's own first value in the wrong case, and the whole
/// catalogue sent as a single value — each only where the catalogue does not hold it, since a
/// catalogue of one value holds its own join.
fn refused_values() -> Vec<String> {
    let catalogue = CONFIGURATION_CHECK_TYPE_VALUES;
    let first = catalogue.first().copied().unwrap_or_default();
    let mut values = vec![
        UNCATALOGUED.to_string(),
        String::new(),
        first.to_lowercase(),
        catalogue.join(", "),
    ];
    values.retain(|value| !catalogue.contains(&value.as_str()));
    values
}

/// The lists one request carries the offending `value` in: alone, carried twice, and at each
/// position among the entries the catalogue DOES hold — the refusal names the first entry
/// outside the catalogue, whichever entry that is.
fn carried(value: &str) -> Vec<(String, Vec<String>)> {
    let catalogued = catalogue();
    let mut rows = vec![
        (format!("{value:?} alone"), vec![value.to_string()]),
        (
            format!("{value:?} twice"),
            vec![value.to_string(), value.to_string()],
        ),
    ];
    for position in 0..=catalogued.len() {
        let mut entries = catalogued.clone();
        entries.insert(position, value.to_string());
        rows.push((
            format!("{value:?} at position {position} of {entries:?}"),
            entries,
        ));
    }
    rows
}

/// The refusal an answer carries, reduced to what the rule is stated in: the HTTP status the
/// error renders with, the wire error code a client branches on, and the sentence.
fn refusal(
    case: &str,
    answer: Result<StartConfigurationChecksOutput, StartConfigurationChecksError>,
) -> (u16, &'static str, String) {
    let error = match answer {
        Err(error) => error,
        Ok(output) => panic!("case {case:?}: expected a refusal, got {output:?}"),
    };
    let message = match &error {
        Scaffolded::Modeled(StartConfigurationChecksErrorModeled::ValidationException(refused)) => {
            refused.message.clone().unwrap_or_default()
        }
        other => panic!("case {case:?}: expected the modelled ValidationException, got {other:?}"),
    };
    (error.http_status(), error.shape_name(), message)
}

/// The `ConfigurationCheckId` of every run an output reports, in the order it reports them.
fn started_check_ids(output: &StartConfigurationChecksOutput) -> Vec<String> {
    output
        .configuration_check_operations
        .as_deref()
        .unwrap_or_default()
        .iter()
        .map(|operation| {
            operation
                .configuration_check_id
                .clone()
                .unwrap_or_default()
        })
        .collect()
}

/// RULE: the handler refuses a check the model's catalogue does not hold, with the one
/// sentence this service refuses an off-catalogue value with, and files no run — whatever
/// form that entry takes and wherever among the request's entries it sits.
#[tokio::test]
async fn the_handler_refuses_a_check_outside_the_catalogue_and_files_no_run() {
    let harness = Harness::new();
    let application_id = "catalogue-guard-host".to_string();
    harness
        .register_settled(std::slice::from_ref(&application_id))
        .await;

    for value in refused_values() {
        let expected = expected_refusal(&value);
        for (case, entries) in carried(&value) {
            let answer = harness.start(&application_id, Some(entries)).await;
            let (status, code, actual) = refusal(&case, answer);
            assert_eq!(status, 400, "case {case:?}: expected 400, got {status}");
            assert_eq!(
                code, VALIDATION_EXCEPTION,
                "case {case:?}: expected {VALIDATION_EXCEPTION}, got {code}"
            );
            assert_eq!(
                actual, expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }

    // Nothing any of those refusals carried reached the store: a refused start files no run,
    // so no record carries a check the catalogue does not hold.
    let listed = harness.listed_check_ids("no run filed", &application_id).await;
    assert!(
        listed.is_empty(),
        "case \"no run filed\": expected a refused start to file no run, got {listed:?}"
    );
}

/// One accepted request: a label, the `ConfigurationCheckIds` it carries (`None` = the
/// member is absent) and the checks it must run, in order.
struct Accepted {
    label: &'static str,
    named: Option<Vec<String>>,
    expected: Vec<String>,
}

/// RULE, the other half: every check the catalogue DOES hold is served by the same handler
/// and read back out of the record it filed — whatever shape the member takes, and with a
/// check named twice run once.
#[tokio::test]
async fn the_handler_serves_every_check_the_catalogue_holds() {
    let harness = Harness::new();
    let catalogued = catalogue();
    let first = catalogued.first().cloned().unwrap_or_default();
    let last = catalogued.last().cloned().unwrap_or_default();
    let rows = vec![
        Accepted {
            label: "no ConfigurationCheckIds member at all",
            named: None,
            expected: catalogued.clone(),
        },
        Accepted {
            label: "an empty ConfigurationCheckIds list",
            named: Some(Vec::new()),
            expected: catalogued.clone(),
        },
        Accepted {
            label: "one check the catalogue holds",
            named: Some(vec![first.clone()]),
            expected: vec![first],
        },
        Accepted {
            label: "every check the catalogue holds",
            named: Some(catalogued.clone()),
            expected: catalogued.clone(),
        },
        Accepted {
            label: "one check named twice",
            named: Some(vec![last.clone(), last.clone()]),
            expected: vec![last],
        },
    ];

    let ids: Vec<String> = (0..rows.len())
        .map(|row| format!("catalogue-guard-{row}"))
        .collect();
    harness.register_settled(&ids).await;

    for (application_id, row) in ids.iter().zip(rows) {
        let case = row.label;
        let expected = row.expected;
        let output = match harness.start(application_id, row.named).await {
            Ok(output) => output,
            Err(error) => panic!("case {case:?}: expected the start to be served, got {error:?}"),
        };
        let started = started_check_ids(&output);
        assert_eq!(
            started, expected,
            "case {case:?}: expected the runs {expected:?}, got {started:?}"
        );

        // Each run the call reports is a persisted record a read answers with the check it
        // was started for.
        for operation in output
            .configuration_check_operations
            .as_deref()
            .unwrap_or_default()
        {
            let operation_id = operation.id.clone().unwrap_or_default();
            let check_id = operation.configuration_check_id.clone().unwrap_or_default();
            let reply = harness
                .send(
                    "/get-configuration-check-operation",
                    json!({"OperationId": operation_id}),
                )
                .await;
            assert_eq!(
                reply.status, 200,
                "case {case:?}: expected 200 from GetConfigurationCheckOperation for \
                 {operation_id:?}, got {reply:?}"
            );
            let read = reply
                .member("ConfigurationCheckOperation")
                .and_then(|run| run.get("ConfigurationCheckId"))
                .and_then(Value::as_str)
                .unwrap_or_default();
            assert_eq!(
                read, check_id,
                "case {case:?}: expected the record {operation_id:?} to report \
                 ConfigurationCheckId {check_id:?}, got {read:?}"
            );
        }

        let mut want = expected;
        want.sort();
        let listed = harness.listed_check_ids(case, application_id).await;
        assert_eq!(
            listed, want,
            "case {case:?}: expected the listing to report {want:?}, got {listed:?}"
        );
    }
}
