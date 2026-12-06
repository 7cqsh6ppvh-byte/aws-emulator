// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for a Voice Connector's TERMINATION settings.
//!
//! Every case drives the real wire path — `MultiServiceRouter::dispatch` with a signed
//! restJson1 request — so routing, deserialization, the modelled constraints, the handler and
//! the response envelope are all exercised, not just the handler body.
//!
//! The rules pinned here, each over a SET of inputs rather than one recorded request:
//!
//! 1. a write of a connector's termination settings REPLACES that connector's whole
//!    configuration with the members the request named plus this service's default for each
//!    member it did not, answers with the configuration as stored, and a later read of the
//!    same connector reports exactly that — so the table below spans the member set (every
//!    member named, each one alone, none at all), the value forms each member takes (the
//!    published `CpsLimit` minimum and a value well above it, both `Disabled` states, one and
//!    several list entries in an order of their own, a calling number written with and
//!    without its leading plus) and a re-write that drops members the previous one named;
//! 2. the settings belong to the connector the path addresses: a connector nothing has
//!    written settings for holds none and so is a miss on the read, two connectors report
//!    their own, and a deleted connector takes its settings with it;
//! 3. a well-formed connector id that names no stored connector is refused — on the write and
//!    on the read alike — with the class the model declares for a lookup failure, and nothing
//!    is written for it;
//! 4. a request outside a constraint the MODEL declares is refused by the input-validation
//!    layer and stores nothing, which the table walks over the published `CpsLimit` bound and
//!    one value past it, the calling number's published expression, and the absent required
//!    member.
//!
//! The harness is the sibling suite's (`crate::voice_connector_lifecycle`): one shared engine,
//! the service, and the router dispatching signed restJson1 requests to it.

use serde_json::{json, Value};

use crate::voice_connector_lifecycle::{call, emulator, Reply, MODELLED_RULE_CLASS};

/// The error class a lookup failure is answered under: the shape the model declares for it
/// (`smithy_query(query="operation", operation="PutVoiceConnectorTermination")` lists
/// `NotFoundException`, `@httpError 404`).
const NOT_FOUND_CLASS: &str = "NotFoundException";

/// The calls-per-second ceiling a configuration whose write named none carries.
/// Source: `smithy_query(query="shape", shape="Termination")`, member `CpsLimit` — "The limit
/// on calls per second. Max value based on account service quota. Default value of 1."
const DEFAULT_CPS_LIMIT: i64 = 1;

/// The lowest `CpsLimit` the model admits: `@range(min: 1)` on `CpsLimit`.
/// Source: `smithy_query(query="shape", shape="Termination")`, member `CpsLimit`.
const MIN_CPS_LIMIT: i64 = 1;

/// Create one Voice Connector and hand back its minted id.
fn connector_body(name: &str) -> Value {
    json!({ "Name": name, "RequireEncryption": true })
}

async fn create_connector(
    router: &smithy_server_runtime::multi_service_router::MultiServiceRouter,
    case: &str,
    name: &str,
) -> String {
    let created = call(router, "POST", "/voice-connectors", Some(connector_body(name))).await;
    assert_eq!(
        created.status,
        201,
        "case {case:?}: expected the connector create to answer HTTP 201, got {} with body {:?}",
        created.status,
        String::from_utf8_lossy(&created.body)
    );
    created.json(case)["VoiceConnector"]["VoiceConnectorId"]
        .as_str()
        .unwrap_or_else(|| {
            panic!(
                "case {case:?}: expected a minted VoiceConnectorId, got {}",
                created.json(case)
            )
        })
        .to_string()
}

/// One row of the write/read-back table: the `Termination` members a write names.
#[derive(Debug, Clone, Default)]
struct TerminationCase {
    label: String,
    cps_limit: Option<i64>,
    default_phone_number: Option<String>,
    calling_regions: Option<Vec<String>>,
    cidr_allowed_list: Option<Vec<String>>,
    disabled: Option<bool>,
}

impl TerminationCase {
    fn new(label: &str) -> Self {
        Self {
            label: label.to_string(),
            ..Self::default()
        }
    }

    fn regions(mut self, regions: &[&str]) -> Self {
        self.calling_regions = Some(regions.iter().map(|region| (*region).to_string()).collect());
        self
    }

    fn cidrs(mut self, blocks: &[&str]) -> Self {
        self.cidr_allowed_list = Some(blocks.iter().map(|block| (*block).to_string()).collect());
        self
    }

    fn cps_limit(mut self, limit: i64) -> Self {
        self.cps_limit = Some(limit);
        self
    }

    fn phone_number(mut self, number: &str) -> Self {
        self.default_phone_number = Some(number.to_string());
        self
    }

    fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = Some(disabled);
        self
    }

    /// The `Termination` structure the request carries: only the members this row names.
    fn request_body(&self) -> Value {
        let mut termination = json!({});
        if let Some(limit) = self.cps_limit {
            termination["CpsLimit"] = json!(limit);
        }
        if let Some(number) = &self.default_phone_number {
            termination["DefaultPhoneNumber"] = json!(number);
        }
        if let Some(regions) = &self.calling_regions {
            termination["CallingRegions"] = json!(regions);
        }
        if let Some(blocks) = &self.cidr_allowed_list {
            termination["CidrAllowedList"] = json!(blocks);
        }
        if let Some(disabled) = self.disabled {
            termination["Disabled"] = json!(disabled);
        }
        json!({ "Termination": termination })
    }

    /// The configuration this row leaves STORED: every member it named, and the service's
    /// default for each member it did not — a ceiling of
    /// [`DEFAULT_CPS_LIMIT`], termination left switched on, and an empty allow list. An
    /// outbound calling number exists only when the write named one.
    fn expected_termination(&self) -> Value {
        let mut expected = json!({
            "CpsLimit": self.cps_limit.unwrap_or(DEFAULT_CPS_LIMIT),
            "CallingRegions": self.calling_regions.clone().unwrap_or_default(),
            "CidrAllowedList": self.cidr_allowed_list.clone().unwrap_or_default(),
            "Disabled": self.disabled.unwrap_or(false),
        });
        if let Some(number) = &self.default_phone_number {
            expected["DefaultPhoneNumber"] = json!(number);
        }
        expected
    }
}

/// The table: rows differ along which members the write names, and along the value forms each
/// member takes — the dimensions the write rule generalises over.
fn termination_cases() -> Vec<TerminationCase> {
    vec![
        TerminationCase::new("every member named")
            .cps_limit(10)
            .phone_number("+15551234567")
            .regions(&["US", "GB", "DE"])
            .cidrs(&["10.24.34.0/23"])
            .disabled(false),
        TerminationCase::new("only the calling regions").regions(&["US"]),
        TerminationCase::new("no member at all"),
        TerminationCase::new("termination switched off")
            .regions(&["US"])
            .disabled(true),
        TerminationCase::new("the published minimum calls-per-second ceiling")
            .cps_limit(MIN_CPS_LIMIT)
            .regions(&["US"]),
        TerminationCase::new("a ceiling well above the minimum")
            .cps_limit(1_000)
            .regions(&["US"]),
        TerminationCase::new("calling regions in an order of their own")
            .regions(&["JP", "BR", "US", "AU"]),
        TerminationCase::new("several allowed address blocks")
            .cidrs(&["10.24.34.0/23", "192.0.2.0/24", "198.51.100.0/27"])
            .regions(&["US"]),
        TerminationCase::new("a calling number written with its leading plus")
            .phone_number("+442071838750")
            .regions(&["GB"]),
        TerminationCase::new("a calling number written without a leading plus")
            .phone_number("15551234567")
            .regions(&["US"]),
        TerminationCase::new("only an outbound calling number").phone_number("+15550100"),
        TerminationCase::new("only a ceiling").cps_limit(25),
    ]
}

/// The `Termination` member of a 200 answer, or a panic naming the case.
fn termination_of(reply: &Reply, case: &str) -> Value {
    let body = reply.json(case);
    assert!(
        body["Termination"].is_object(),
        "case {case:?}: expected a Termination object, got {body}"
    );
    body["Termination"].clone()
}

/// RULE 1: a write replaces the connector's whole termination configuration with the members
/// the request named plus the service's default for each one it did not, answers with the
/// configuration as stored, and the following read reports exactly that.
#[tokio::test]
async fn a_write_persists_the_configuration_and_the_read_reports_it_back() {
    let router = emulator();

    for case in termination_cases() {
        let label = case.label.clone();
        let id = create_connector(&router, &label, "termination-connector").await;

        let written = call(
            &router,
            "PUT",
            &format!("/voice-connectors/{id}/termination"),
            Some(case.request_body()),
        )
        .await;
        assert_eq!(
            written.status,
            200,
            "case {label:?}: expected HTTP 200, got {} with body {:?}",
            written.status,
            String::from_utf8_lossy(&written.body)
        );
        let answered = termination_of(&written, &label);
        assert_eq!(
            answered,
            case.expected_termination(),
            "case {label:?}: expected the write to answer {}, got {answered}",
            case.expected_termination()
        );

        let read = call(
            &router,
            "GET",
            &format!("/voice-connectors/{id}/termination"),
            None,
        )
        .await;
        assert_eq!(
            read.status,
            200,
            "case {label:?}: expected the read to answer HTTP 200, got {} with body {:?}",
            read.status,
            String::from_utf8_lossy(&read.body)
        );
        let reported = termination_of(&read, &label);
        assert_eq!(
            reported, answered,
            "case {label:?}: expected the read to report the written {answered}, got {reported}"
        );

        // A read reports; reading twice cannot change what the second read sees.
        let read_again = call(
            &router,
            "GET",
            &format!("/voice-connectors/{id}/termination"),
            None,
        )
        .await;
        let reported_again = termination_of(&read_again, &label);
        assert_eq!(
            reported_again, reported,
            "case {label:?}: expected a second read to report {reported}, got {reported_again}"
        );
    }
}

/// RULE 1, the re-write half: a second write REPLACES the configuration rather than merging
/// into it, so a member the first write named and the second did not is back at its default.
#[tokio::test]
async fn a_second_write_replaces_the_whole_configuration() {
    let router = emulator();
    let rows: Vec<(TerminationCase, TerminationCase)> = vec![
        (
            TerminationCase::new("a full configuration replaced by a bare one")
                .cps_limit(40)
                .phone_number("+15551234567")
                .regions(&["US", "CA"])
                .cidrs(&["10.24.34.0/23"])
                .disabled(true),
            TerminationCase::new("the bare replacement").regions(&["GB"]),
        ),
        (
            TerminationCase::new("a bare configuration replaced by a full one").regions(&["US"]),
            TerminationCase::new("the full replacement")
                .cps_limit(7)
                .phone_number("+493012345678")
                .regions(&["DE", "FR"])
                .cidrs(&["192.0.2.0/24"])
                .disabled(false),
        ),
        (
            TerminationCase::new("a configuration replaced by an empty one")
                .cps_limit(3)
                .regions(&["US"])
                .cidrs(&["192.0.2.0/24"]),
            TerminationCase::new("the empty replacement"),
        ),
    ];

    for (first, second) in rows {
        let label = format!("{} then {}", first.label, second.label);
        let id = create_connector(&router, &label, "rewritten-connector").await;
        let path = format!("/voice-connectors/{id}/termination");

        for case in [&first, &second] {
            let written = call(&router, "PUT", &path, Some(case.request_body())).await;
            assert_eq!(
                written.status,
                200,
                "case {label:?}: expected the {} write to answer HTTP 200, got {} with body {:?}",
                case.label,
                written.status,
                String::from_utf8_lossy(&written.body)
            );
        }

        let read = call(&router, "GET", &path, None).await;
        let reported = termination_of(&read, &label);
        assert_eq!(
            reported,
            second.expected_termination(),
            "case {label:?}: expected the read to report only the second write's {}, got {reported}",
            second.expected_termination()
        );
    }
}

/// RULE 2: the settings belong to the connector the path addresses — a connector nothing has
/// written settings for reports none, two connectors report their own, and a deleted connector
/// takes its settings with it.
#[tokio::test]
async fn the_configuration_belongs_to_the_connector_the_path_addresses() {
    let router = emulator();
    let case = "settings are per connector";

    let untouched = create_connector(&router, case, "untouched-connector").await;
    let first = create_connector(&router, case, "first-connector").await;
    let second = create_connector(&router, case, "second-connector").await;

    // A connector nothing has written settings for holds none, and the read of the
    // configuration is a miss on it rather than a report of one nobody wrote.
    let unwritten = call(
        &router,
        "GET",
        &format!("/voice-connectors/{untouched}/termination"),
        None,
    )
    .await;
    assert_eq!(
        unwritten.status,
        404,
        "case {case:?}: expected HTTP 404 for a connector with no termination settings, got {} with body {:?}",
        unwritten.status,
        String::from_utf8_lossy(&unwritten.body)
    );
    assert_eq!(
        unwritten.json(case)["Message"],
        json!(format!(
            "Could not find Termination for VoiceConnector {untouched}"
        )),
        "case {case:?}: expected the refusal to name the missing settings of the connector it \
         resolved, got {}",
        unwritten.json(case)
    );

    let first_case = TerminationCase::new("the first connector's")
        .cps_limit(5)
        .regions(&["US"]);
    let second_case = TerminationCase::new("the second connector's")
        .cps_limit(50)
        .regions(&["GB", "IE"])
        .disabled(true);
    for (id, written) in [(&first, &first_case), (&second, &second_case)] {
        let reply = call(
            &router,
            "PUT",
            &format!("/voice-connectors/{id}/termination"),
            Some(written.request_body()),
        )
        .await;
        assert_eq!(
            reply.status,
            200,
            "case {case:?}: expected {} write to answer HTTP 200, got {} with body {:?}",
            written.label,
            reply.status,
            String::from_utf8_lossy(&reply.body)
        );
    }

    for (id, written) in [(&first, &first_case), (&second, &second_case)] {
        let read = call(
            &router,
            "GET",
            &format!("/voice-connectors/{id}/termination"),
            None,
        )
        .await;
        let reported = termination_of(&read, case);
        assert_eq!(
            reported,
            written.expected_termination(),
            "case {case:?}: expected {} settings {}, got {reported}",
            written.label,
            written.expected_termination()
        );
    }

    // The untouched connector is still untouched: another connector's write reached only its
    // own record.
    let still_unwritten = call(
        &router,
        "GET",
        &format!("/voice-connectors/{untouched}/termination"),
        None,
    )
    .await;
    assert_eq!(
        still_unwritten.status, 404,
        "case {case:?}: expected the untouched connector to still hold no settings, got {} with \
         body {}",
        still_unwritten.status,
        still_unwritten.json(case)
    );

    // A deleted connector takes its termination settings with it: the read is the lookup
    // failure, not a report of the settings that connector held.
    let deleted = call(&router, "DELETE", &format!("/voice-connectors/{first}"), None).await;
    assert_eq!(
        deleted.status,
        204,
        "case {case:?}: expected the connector delete to answer HTTP 204, got {} with body {:?}",
        deleted.status,
        String::from_utf8_lossy(&deleted.body)
    );
    let after_delete = call(
        &router,
        "GET",
        &format!("/voice-connectors/{first}/termination"),
        None,
    )
    .await;
    assert_eq!(
        after_delete.status, 404,
        "case {case:?}: expected HTTP 404 after the connector was deleted, got {}",
        after_delete.status
    );
}

/// RULE 3: a well-formed connector id that names no stored connector is refused — on the write
/// and on the read alike — with the class the model declares for a lookup failure, and a
/// sentence naming the id the request gave.
#[tokio::test]
async fn an_id_naming_no_connector_is_a_lookup_failure() {
    let router = emulator();
    // Both id forms the modelled pattern admits: 21 and 22 characters of `[a-z0-9]`, and the
    // UUID form. Source: `smithy_query(query="operation",
    // operation="PutVoiceConnectorTermination")`, member `VoiceConnectorId`.
    let absent_ids = [
        ("a 21-character id", "abcdefghijklmnopqrstu"),
        ("a 22-character id", "abcdefghijklmnopqrstuv"),
        ("a uuid-form id", "0f1e2d3c-4b5a-6978-8765-43210fedcba9"),
    ];
    let written = TerminationCase::new("a configuration for an absent connector").regions(&["US"]);

    for (label, id) in absent_ids {
        let path = format!("/voice-connectors/{id}/termination");
        // The SENTENCE is worded for the lookup the request made: the READ resolves the
        // connector AND the termination configuration held on it, and states both, while the
        // WRITE states the connector it could not resolve. `voice_connector_termination_not_found.rs`
        // is the suite that pins the read's sentence across the whole id catalog.
        for (method, body, expected) in [
            (
                "PUT",
                Some(written.request_body()),
                format!("Could not find VoiceConnector with Id '{id}'"),
            ),
            (
                "GET",
                None,
                format!(
                    "Could not find VoiceConnector or Termination for voiceConnector '{id}'"
                ),
            ),
        ] {
            let case = format!("{label} on {method}");
            let reply = call(&router, method, &path, body).await;
            assert_eq!(
                reply.status,
                404,
                "case {case:?}: expected HTTP 404, got {} with body {:?}",
                reply.status,
                String::from_utf8_lossy(&reply.body)
            );
            let class = reply.error_code(&case);
            assert_eq!(
                class, NOT_FOUND_CLASS,
                "case {case:?}: expected the {NOT_FOUND_CLASS} class, got {class:?}"
            );
            let message = reply.json(&case)["Message"]
                .as_str()
                .unwrap_or_else(|| {
                    panic!(
                        "case {case:?}: expected a Message member, got {}",
                        reply.json(&case)
                    )
                })
                .to_string();
            assert_eq!(
                message, expected,
                "case {case:?}: expected the refusal worded for this path, {expected:?}, got \
                 {message:?}"
            );
        }
    }
}

/// RULE 4: a request outside a constraint the MODEL declares is refused by the
/// input-validation layer and stores nothing — walked over the published `CpsLimit` bound and
/// one value past it, the calling number's published expression, and the absent required
/// member.
#[tokio::test]
async fn a_request_outside_a_modelled_constraint_is_refused_and_stores_nothing() {
    let router = emulator();
    let id = create_connector(&router, "modelled constraints", "constrained-connector").await;
    let path = format!("/voice-connectors/{id}/termination");

    // The value AT the published bound is admitted; the one past it is refused. The calling
    // number's expression is `^\+?[1-9]\d{1,14}$`
    // (`smithy_query(query="shape", shape="Termination")`, member `DefaultPhoneNumber`), so a
    // number whose first digit is zero and one carrying a separator are both outside it.
    // (case, the request body, whether it is admitted)
    let rows: Vec<(&str, Value, bool)> = vec![
        (
            "a ceiling at the published minimum",
            json!({ "Termination": { "CpsLimit": MIN_CPS_LIMIT, "CallingRegions": ["US"] } }),
            true,
        ),
        (
            "a ceiling one below the published minimum",
            json!({ "Termination": { "CpsLimit": MIN_CPS_LIMIT - 1, "CallingRegions": ["US"] } }),
            false,
        ),
        (
            "a ceiling well below the published minimum",
            json!({ "Termination": { "CpsLimit": -25, "CallingRegions": ["US"] } }),
            false,
        ),
        (
            "a calling number inside the published expression",
            json!({ "Termination": { "DefaultPhoneNumber": "+15551234567" } }),
            true,
        ),
        (
            "a calling number whose first digit is zero",
            json!({ "Termination": { "DefaultPhoneNumber": "+05551234567" } }),
            false,
        ),
        (
            "a calling number carrying separators",
            json!({ "Termination": { "DefaultPhoneNumber": "+1-555-123-4567" } }),
            false,
        ),
        (
            "no termination structure at all",
            json!({}),
            false,
        ),
    ];

    for (case, body, admitted) in rows {
        let reply = call(&router, "PUT", &path, Some(body)).await;
        if admitted {
            assert_eq!(
                reply.status,
                200,
                "case {case:?}: expected HTTP 200, got {} with body {:?}",
                reply.status,
                String::from_utf8_lossy(&reply.body)
            );
            continue;
        }
        assert_eq!(
            reply.status,
            400,
            "case {case:?}: expected HTTP 400, got {} with body {:?}",
            reply.status,
            String::from_utf8_lossy(&reply.body)
        );
        let class = reply.error_code(case);
        assert_eq!(
            class, MODELLED_RULE_CLASS,
            "case {case:?}: expected the {MODELLED_RULE_CLASS} class, got {class:?}"
        );
    }

    // Nothing the refused requests carried reached the store: the connector still holds the
    // last configuration a request INSIDE every modelled constraint wrote.
    let read = call(&router, "GET", &path, None).await;
    let reported = termination_of(&read, "modelled constraints");
    assert_eq!(
        reported,
        TerminationCase::new("the last admitted write")
            .phone_number("+15551234567")
            .expected_termination(),
        "case {:?}: expected the last admitted write's configuration, got {reported}",
        "modelled constraints"
    );
}
