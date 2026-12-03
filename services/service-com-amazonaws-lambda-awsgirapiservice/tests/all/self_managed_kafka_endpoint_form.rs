// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the well-formedness `CreateEventSourceMapping` holds the bootstrap
//! servers of a SELF-MANAGED Apache Kafka cluster to.
//!
//! The rule under test: each entry of `SelfManagedEventSource$Endpoints` is one broker
//! ADDRESS a poller would connect to, so its host part has to be a name the domain name
//! system admits — at most 253 characters written out, each label at most 63 (RFC 1035
//! §2.3.4) — and a request naming an entry outside that is refused with HTTP 400
//! `InvalidParameterValueException` and the sentence `Malformed self managed event source
//! endpoints provided`, creating nothing, however well the member's own modelled bounds
//! (`Endpoint`: `@length` 1..300 plus the `host:port` `@pattern`, from
//! `smithy_query(query="shape", shape="Endpoint")`) admit it.
//!
//! Every row drives real HTTP requests through the router over the one harness this test
//! binary has for them ([`crate::event_source_mappings`]) and reads the function's mappings
//! back through `ListEventSourceMappings` and `GetEventSourceMapping`, so a refusal that was
//! answered after a mapping had already been minted, or an acceptance that did not store the
//! servers it was sent, fails here. The rows differ along what the rule generalises over: the
//! length of the host (each published bound and one past it, up to the modelled ceiling), how
//! that length is distributed over labels, and how many servers name the cluster and which of
//! them is the malformed one.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::event_source_mappings::{
    await_mapping_state, create_function, create_mapping, get_mapping, list_mappings,
    refusal_message, router_on, Answer, STATE_DISABLED,
};

/// The function every row of this suite maps: the rows that are refused must leave the
/// mappings of exactly this function untouched.
const FUNCTION: &str = "esm-self-managed-endpoint-form";

/// The longest a domain name can be written out (RFC 1035 §2.3.4: 255 octets of wire form,
/// less the first label's length byte and the root's terminating zero).
const MAX_HOST_NAME_CHARACTERS: usize = 253;

/// The longest one label of a domain name can be (RFC 1035 §2.3.4).
const MAX_HOST_LABEL_CHARACTERS: usize = 63;

/// The `@length` ceiling the model puts on one `Endpoint`
/// (`smithy_query(query="shape", shape="Endpoint")`), which is wider than any host name.
const MODELLED_ENDPOINT_CEILING: usize = 300;

/// The port every entry of this suite ends with, the Kafka default.
const PORT: &str = ":9092";

/// The sentence Lambda refuses a malformed `Endpoints` value with — fixed text, carrying no
/// part of the request.
const MALFORMED: &str = "Malformed self managed event source endpoints provided";

/// The modelled 400 a malformed value is refused under.
const INVALID_PARAMETER: &str = "InvalidParameterValueException";

/// One bootstrap-server entry whose host is `length` characters long, built from labels the
/// member's own modelled expression admits (letters, dot-separated, none empty), under a
/// distinct leading label `seed` so two rows never name the same cluster.
fn entry_with_host_of(seed: &str, length: usize) -> String {
    let mut labels: Vec<String> = vec![seed.to_string()];
    let mut remaining = length - seed.len();
    while remaining > 0 {
        // One separator joins this label to the ones already built.
        let separator = usize::from(!labels.is_empty());
        let label = (remaining - separator).min(MAX_HOST_LABEL_CHARACTERS);
        labels.push("b".repeat(label));
        remaining -= label + separator;
    }
    let host = labels.join(".");
    assert_eq!(
        host.len(),
        length,
        "the row's host must be {length} characters long, got {}",
        host.len()
    );
    format!("{host}{PORT}")
}

/// A `SelfManagedEventSource` naming `servers` as the cluster's brokers: "The list of
/// bootstrap servers for your Kafka brokers in the following format:
/// `"KAFKA_BOOTSTRAP_SERVERS": ["abc.xyz.com:xxxx","abc2.xyz.com:xxxx"]`".
fn self_managed(servers: &[String]) -> Value {
    json!({ "Endpoints": { "KAFKA_BOOTSTRAP_SERVERS": servers } })
}

/// The create body a row sends: the cluster it names, the topic it consumes inside it, and
/// polling left OFF, so the mapping an accepted row stands up settles terminal.
fn create_body(servers: &[String], topic: &str) -> Value {
    json!({
        "FunctionName": FUNCTION,
        "SelfManagedEventSource": self_managed(servers),
        "Topics": [topic],
        "StartingPosition": "LATEST",
        "Enabled": false,
    })
}

/// One row: the servers that name the cluster, the topic consumed inside it, and whether the
/// create must be accepted.
struct EndpointCase {
    name: &'static str,
    servers: Vec<String>,
    topic: String,
    accepted: bool,
}

/// The rows: the host lengths and label lengths around each bound, and a cluster of several
/// brokers with the malformed one in either position.
fn endpoint_cases() -> Vec<EndpointCase> {
    let label_at_the_bound = "b".repeat(MAX_HOST_LABEL_CHARACTERS);
    let label_past_the_bound = "b".repeat(MAX_HOST_LABEL_CHARACTERS + 1);
    let one_past_the_name_bound = entry_with_host_of("past", MAX_HOST_NAME_CHARACTERS + 1);
    vec![
        EndpointCase {
            name: "a short host of several labels",
            servers: vec![format!("broker-1.example.invalid{PORT}")],
            topic: "orders-short".to_string(),
            accepted: true,
        },
        EndpointCase {
            name: "a single-label host",
            servers: vec![format!("broker-single{PORT}")],
            topic: "orders-single".to_string(),
            accepted: true,
        },
        EndpointCase {
            name: "a host well inside the name bound",
            servers: vec![entry_with_host_of("mid", 200)],
            topic: "orders-mid".to_string(),
            accepted: true,
        },
        EndpointCase {
            name: "a host at the 253-character name bound",
            servers: vec![entry_with_host_of("bound", MAX_HOST_NAME_CHARACTERS)],
            topic: "orders-bound".to_string(),
            accepted: true,
        },
        EndpointCase {
            name: "a label at the 63-character label bound",
            servers: vec![format!("{label_at_the_bound}.example.invalid{PORT}")],
            topic: "orders-label-bound".to_string(),
            accepted: true,
        },
        EndpointCase {
            name: "two short hosts",
            servers: vec![
                format!("broker-a.example.invalid{PORT}"),
                format!("broker-b.example.invalid{PORT}"),
            ],
            topic: "orders-two".to_string(),
            accepted: true,
        },
        EndpointCase {
            name: "a host one past the 253-character name bound",
            servers: vec![one_past_the_name_bound.clone()],
            topic: "orders-past-bound".to_string(),
            accepted: false,
        },
        EndpointCase {
            name: "a host filling the modelled 300-character ceiling",
            servers: vec![entry_with_host_of(
                "ceiling",
                MODELLED_ENDPOINT_CEILING - PORT.len(),
            )],
            topic: "orders-ceiling".to_string(),
            accepted: false,
        },
        EndpointCase {
            name: "a label one past the 63-character label bound",
            servers: vec![format!("{label_past_the_bound}.example.invalid{PORT}")],
            topic: "orders-past-label".to_string(),
            accepted: false,
        },
        EndpointCase {
            name: "a malformed host beside a well-formed one",
            servers: vec![
                format!("broker-c.example.invalid{PORT}"),
                one_past_the_name_bound.clone(),
            ],
            topic: "orders-mixed".to_string(),
            accepted: false,
        },
        EndpointCase {
            name: "a well-formed host beside a malformed one",
            servers: vec![
                one_past_the_name_bound,
                format!("broker-d.example.invalid{PORT}"),
            ],
            topic: "orders-mixed-other".to_string(),
            accepted: false,
        },
    ]
}

/// The `SelfManagedEventSource` an answer reports, or `Value::Null` when it reports none.
fn reported_source(answer: &Answer) -> Value {
    answer
        .json()
        .get("SelfManagedEventSource")
        .cloned()
        .unwrap_or(Value::Null)
}

/// The UUIDs `ListEventSourceMappings` reports for [`FUNCTION`], in a fixed order.
async fn mapped_uuids(router: &MultiServiceRouter) -> Vec<String> {
    let answer = list_mappings(router, &format!("FunctionName={FUNCTION}")).await;
    assert_eq!(
        answer.status,
        200,
        "ListEventSourceMappings must answer 200, got {} {}",
        answer.status,
        answer.text()
    );
    let mut uuids = answer.listed_uuids();
    uuids.sort();
    uuids
}

#[tokio::test]
async fn a_bootstrap_server_is_taken_only_when_its_host_is_a_name() {
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = router_on(&engine);
    create_function(&router, FUNCTION).await;

    // (the UUID, the servers it was created with) of every row that was accepted, which is
    // what the function must still list after every refusal.
    let mut created: Vec<(String, Vec<String>)> = Vec::new();

    for case in endpoint_cases() {
        let EndpointCase {
            name,
            servers,
            topic,
            accepted,
        } = case;
        let body = create_body(&servers, &topic);
        let answer = create_mapping(&router, &body).await;

        if accepted {
            assert_eq!(
                answer.status,
                202,
                "case {name:?}: a host the name system admits must be accepted, got {} {}",
                answer.status,
                answer.text()
            );
            let uuid = answer
                .string("UUID")
                .unwrap_or_else(|| panic!("case {name:?}: the accepted create must report a UUID"));
            let answered = reported_source(&answer);
            assert_eq!(
                answered,
                self_managed(&servers),
                "case {name:?}: expected the create to answer the servers it was sent, got \
                 {answered:?}"
            );
            created.push((uuid, servers));
        } else {
            assert_eq!(
                answer.status,
                400,
                "case {name:?}: a host no name system admits must be refused 400, got {} {}",
                answer.status,
                answer.text()
            );
            let code = answer.error_code().rsplit('#').next().unwrap_or_default().to_string();
            assert_eq!(
                code, INVALID_PARAMETER,
                "case {name:?}: expected {INVALID_PARAMETER}, got {code:?}"
            );
            let message = refusal_message(&answer).unwrap_or_else(|| answer.text());
            assert_eq!(
                message, MALFORMED,
                "case {name:?}: expected the refusal {MALFORMED:?}, got {message:?}"
            );
            assert!(
                answer.string("UUID").is_none(),
                "case {name:?}: the refused create must mint no mapping, got {}",
                answer.text()
            );
        }

        // Whatever the row asked for, the function lists exactly the mappings the accepted
        // rows stood up: a refusal creates nothing.
        let listed = mapped_uuids(&router).await;
        let mut expected: Vec<String> =
            created.iter().map(|(uuid, _)| uuid.clone()).collect();
        expected.sort();
        assert_eq!(
            listed, expected,
            "case {name:?}: expected the function to list {expected:?}, got {listed:?}"
        );
    }

    // Every mapping an accepted row stood up still reports the servers it was created with,
    // read back through `GetEventSourceMapping`, and settles into the terminal state its
    // `Enabled` setting asks for.
    for (uuid, servers) in &created {
        let case = format!("the mapping {uuid} of {servers:?}");
        await_mapping_state(&router, &case, uuid, STATE_DISABLED).await;
        let read = get_mapping(&router, uuid).await;
        assert_eq!(
            read.status,
            200,
            "case {case:?}: GetEventSourceMapping must answer 200, got {} {}",
            read.status,
            read.text()
        );
        let reported = reported_source(&read);
        assert_eq!(
            reported,
            self_managed(servers),
            "case {case:?}: expected the stored servers to be unchanged, got {reported:?}"
        );
    }
}
