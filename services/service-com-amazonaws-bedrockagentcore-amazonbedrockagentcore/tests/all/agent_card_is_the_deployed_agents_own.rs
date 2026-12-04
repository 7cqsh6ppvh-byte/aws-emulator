// SPDX-License-Identifier: CC0-1.0

//! What a read of an agent runtime's A2A agent card answers is the document the DEPLOYED CODE
//! served, at the route a card is read at.
//!
//! The rule under test: **the A2A agent card of an agent runtime is a document the agent's own
//! code serves, so a read of it is delivered to that code as a GET of the card's own route and
//! is answered with the status, media type and body that code wrote — and a deployment that
//! stands up no server for the route serves no card at all, which is reported rather than
//! answered with a document this emulator composed.**
//!
//! The rows differ along what the rule generalises over:
//!
//! * the CARD the code serves: a flat card, one carrying a nested object, one carrying a list
//!   of skills, numbers and booleans — every JSON form a card document can be made of;
//! * the STATUS the code serves the route with: the success it serves a card in, and a
//!   non-success it serves no card in;
//! * HOW the deployment serves its traffic: code that stands a server up, and code that
//!   registers only the entry point an invocation is delivered to, which serves no card.
//!
//! Every row's card carries a marker of its own, and the handler writes the request's own
//! method, route and session into what it serves, so no document this emulator composed could
//! pass a row. Nothing here sleeps and nothing is asserted about the wall clock.

use std::collections::BTreeMap;

use ::service_com_amazonaws_lambda_awsgirapiservice::state::execution::package::PackageModule;
use service_com_amazonaws_bedrockagentcore_amazonbedrockagentcore as agentcore;

/// The file every deployment below is named by.
const ENTRY_FILE: &str = "main.py";

/// The session every read of these rows reaches the agent in: a `runtimeSessionId` of the
/// length that member admits (`SessionType`, 33..256).
const SESSION: &str = "agent-card-read-session-000000001";

/// The ARN a read of these rows addresses.
const RUNTIME_ARN: &str =
    "arn:aws:bedrock-agentcore:us-east-1:000000000000:runtime/cardAgent-abcdefghij";

/// An agent that SERVES its card at the card's route, answering `status` with `card` and
/// writing the request's own method, route and session into what it serves.
fn serving_the_card(card: &::serde_json::Value, status: u16) -> String {
    format!(
        r#"
import json
from http.server import BaseHTTPRequestHandler, HTTPServer

CARD = json.loads({card:?})


class Handler(BaseHTTPRequestHandler):
    def do_GET(self):
        served = dict(CARD)
        served["readAt"] = self.path
        served["readWith"] = self.command
        served["readInSession"] = self.headers.get(
            "X-Amzn-Bedrock-AgentCore-Runtime-Session-Id"
        )
        body = json.dumps(served).encode("utf-8")
        self.send_response({status})
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_POST(self):
        answer = json.dumps({{"answer": "invoked"}}).encode("utf-8")
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(answer)))
        self.end_headers()
        self.wfile.write(answer)

    def log_message(self, template, *held):
        return None


if __name__ == "__main__":
    HTTPServer(("0.0.0.0", 8080), Handler).serve_forever()
"#,
        card = card.to_string()
    )
}

/// An agent that registers only the entry point an INVOCATION is delivered to: it stands up no
/// server, so there is nothing serving the route a card is read at.
fn serving_only_its_invocation() -> String {
    r#"
from bedrock_agentcore.runtime import BedrockAgentCoreApp

app = BedrockAgentCoreApp()


@app.entrypoint
def invoke(payload):
    return {"answer": "invoked"}


app.run()
"#
    .to_string()
}

/// Read the card of ONE deployment of `source`, exactly as the operation does.
async fn read(source: String) -> Result<agentcore::state::AgentAnswer, agentcore::state::AgentRunFailure>
{
    let modules = vec![PackageModule {
        path: ENTRY_FILE.to_string(),
        source,
    }];
    let entry_point = vec![ENTRY_FILE.to_string()];
    let environment = BTreeMap::new();
    agentcore::state::read_agent_card(&agentcore::state::AgentCardRead {
        modules: &modules,
        entry_point: &entry_point,
        session_id: SESSION,
        invoked_arn: RUNTIME_ARN,
        environment: &environment,
    })
    .await
    .answered
}

/// The cards the rows below deploy: every JSON form a card document is made of, each with a
/// marker of its own. The member names are the A2A agent card's own (`agentCard` is a document
/// — `smithy_query(query="shape",shape="AgentCard")` states no members — so what a card
/// carries is the agent's, and this suite asserts the document round-trips member for member
/// rather than any one shape of card).
fn cards() -> Vec<(&'static str, ::serde_json::Value)> {
    vec![
        (
            "a flat card",
            ::serde_json::json!({
                "protocolVersion": "0.3.0",
                "name": "flat-card-marker",
                "version": "1.0.0",
            }),
        ),
        (
            "a card carrying a nested object",
            ::serde_json::json!({
                "protocolVersion": "0.3.0",
                "name": "nested-card-marker",
                "capabilities": {"streaming": true, "pushNotifications": false},
            }),
        ),
        (
            "a card carrying a list, numbers and a null",
            ::serde_json::json!({
                "protocolVersion": "0.3.0",
                "name": "listed-card-marker",
                "skills": [
                    {"id": "summarise", "tags": ["text", "docs"]},
                    {"id": "translate", "tags": []},
                ],
                "maxTurns": 7,
                "temperature": 0.25,
                "provider": ::serde_json::Value::Null,
            }),
        ),
    ]
}

/// RULE: a read of the agent card is answered with the document the deployed code served at
/// the card's route, member for member, whatever that document is made of.
#[tokio::test]
async fn a_card_read_answers_the_document_the_deployed_code_served() {
    // The rows are delivered together: each read happens on a thread of its own, so the suite
    // costs about one read's host time rather than one per row.
    let mut running = Vec::new();
    for (case, card) in cards() {
        let reading = ::tokio::spawn(read(serving_the_card(&card, 200)));
        running.push((case, card, reading));
    }
    for (case, card, reading) in running {
        let answered = reading.await.expect("the card read's task ended");
        let answer = match answered {
            Ok(answer) => answer,
            Err(failure) => {
                panic!("case {case:?}: expected the card the deployed code served, got {failure:?}")
            }
        };
        assert_eq!(
            answer.status, 200,
            "case {case:?}: expected the status the deployed code served the card with (200), \
             got {} with {:?}",
            answer.status,
            String::from_utf8_lossy(&answer.body)
        );
        let served: ::serde_json::Value =
            ::serde_json::from_slice(&answer.body).unwrap_or(::serde_json::Value::Null);
        let members = card.as_object().expect("the row's card is an object");
        for (name, value) in members {
            assert_eq!(
                served.get(name),
                Some(value),
                "case {case:?}: expected the card's {name:?} to be served as {value}, got \
                 {served}"
            );
        }
        // The read really reached the agent as a GET of the card's own route, in the session
        // it was addressed under: the handler wrote each of the three itself.
        assert_eq!(
            served.get("readAt").and_then(::serde_json::Value::as_str),
            Some(agentcore::state::AGENT_CARD_ROUTE),
            "case {case:?}: expected the read to reach the agent at {:?}, got {served}",
            agentcore::state::AGENT_CARD_ROUTE
        );
        assert_eq!(
            served.get("readWith").and_then(::serde_json::Value::as_str),
            Some("GET"),
            "case {case:?}: expected the read to reach the agent as a GET, got {served}"
        );
        assert_eq!(
            served
                .get("readInSession")
                .and_then(::serde_json::Value::as_str),
            Some(SESSION),
            "case {case:?}: expected the read to reach the agent in the session it was \
             addressed under, got {served}"
        );
    }
}

/// RULE: the answer carries the status the deployed code served the card's route with, so code
/// that answers the route with a non-success served no card there — and code that stands up no
/// server at all serves none either, which is reported as the deployment's own doing and names
/// the route the card is read at.
#[tokio::test]
async fn code_that_serves_no_card_at_the_route_answers_no_card() {
    let card = ::serde_json::json!({"protocolVersion": "0.3.0", "name": "withheld-marker"});
    // (case, the status the deployed code answers the card's route with)
    let refusing: [(&str, u16); 2] = [
        ("code that answers the card's route with a client error", 404),
        ("code that answers the card's route with a server error", 503),
    ];
    let mut running = Vec::new();
    for (case, status) in refusing {
        let reading = ::tokio::spawn(read(serving_the_card(&card, status)));
        running.push((case, status, reading));
    }
    let without_a_server = ::tokio::spawn(read(serving_only_its_invocation()));

    for (case, status, reading) in running {
        let answered = reading.await.expect("the card read's task ended");
        let answer = match answered {
            Ok(answer) => answer,
            Err(failure) => panic!(
                "case {case:?}: expected the answer the deployed code served, got {failure:?}"
            ),
        };
        assert_eq!(
            answer.status, status,
            "case {case:?}: expected the status the deployed code served ({status}), got {} with \
             {:?}",
            answer.status,
            String::from_utf8_lossy(&answer.body)
        );
    }

    let case = "code that registers only the entry point an invocation is delivered to";
    let answered = without_a_server.await.expect("the card read's task ended");
    let failure = match answered {
        Ok(answer) => panic!(
            "case {case:?}: expected no card to be served, got {} with {:?}",
            answer.status,
            String::from_utf8_lossy(&answer.body)
        ),
        Err(failure) => failure,
    };
    let reported = format!("{failure:?}");
    assert!(
        reported.contains(agentcore::state::AGENT_CARD_ROUTE),
        "case {case:?}: expected the report to name the route a card is read at ({:?}), got \
         {reported:?}",
        agentcore::state::AGENT_CARD_ROUTE
    );
}
