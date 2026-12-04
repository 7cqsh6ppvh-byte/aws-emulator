// SPDX-License-Identifier: CC0-1.0

//! The provisioning rule a scope follows: setting a scope up is finished by the
//! time `CreateScope` answers, so the terminal `SUCCEEDED` is owed from the create
//! instant.
//!
//! `CreateScope` answers with the model's non-terminal `IN_PROGRESS` (`ScopeStatus`,
//! `smithy_query(query="shape",shape="ScopeStatus")`: SUCCEEDED | IN_PROGRESS |
//! FAILED | DEACTIVATING | DEACTIVATED), and the FIRST call that reads the scope
//! back — `GetScope`, `ListScopes` or the `@idempotent` replay of the create itself
//! — reports `SUCCEEDED`. Nothing a caller does influences that, so what it
//! observes never depends on how it spaces its calls: one probe is enough, and a
//! client that polls with a bounded budget converges on its first look.
//!
//! The table below spans what the rule generalizes over — how many targets a scope
//! carries, whether it carries tags or a `clientToken`, which Region the create is
//! signed for, and which reader asks — and the second test drives the whole control
//! flow a client runs over a fresh scope (create, read, reference it from a monitor,
//! delete) without waiting for the clock at any point.

use serde_json::{json, Value};

use crate::harness::{client_token, targets, Answer, Emulator, REGION};

/// The status `CreateScope` answers with for a scope it has just minted.
const CREATE_STATUS: &str = "IN_PROGRESS";

/// The status every reader of that scope answers with afterwards.
const SETTLED_STATUS: &str = "SUCCEEDED";

/// The whole message a delete of a still-referenced scope is refused with.
const SCOPE_IN_USE: &str = "Scope can't be deleted as there's monitors associated with it";

/// One row of the fresh-scope table.
struct Row {
    /// What this row varies, named in every assertion.
    case: &'static str,
    /// The Region the create is signed for, which is also the Region the scope's
    /// slot is counted in.
    region: &'static str,
    /// The `CreateScope` body.
    body: Value,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "one target, no tags, no clientToken",
            region: REGION,
            body: json!({ "targets": targets(&[("123456789012", "us-east-1")]) }),
        },
        Row {
            case: "two targets and tags",
            region: "eu-central-1",
            body: json!({
                "targets": targets(&[
                    ("123456789012", "eu-central-1"),
                    ("210987654321", "eu-west-1"),
                ]),
                "tags": { "team": "net", "env": "test" }
            }),
        },
        Row {
            case: "three targets and a clientToken",
            region: "ap-northeast-1",
            body: json!({
                "targets": targets(&[
                    ("111111111111", "ap-northeast-1"),
                    ("222222222222", "ap-southeast-1"),
                    ("333333333333", "ap-south-1"),
                ]),
                "clientToken": client_token(91)
            }),
        },
        Row {
            case: "one target, a clientToken and one tag",
            region: "sa-east-1",
            body: json!({
                "targets": targets(&[("444444444444", "sa-east-1")]),
                "clientToken": client_token(92),
                "tags": { "owner": "platform" }
            }),
        },
    ]
}

/// The status the scope `scope_id` carries in the listing, as `ListScopes` reports
/// it.
async fn listed_status(emulator: &Emulator, scope_id: &str) -> String {
    let listing = emulator.list_scopes("").await;
    assert_eq!(
        listing.status, 200,
        "the listing must be readable, got {} with body {}",
        listing.status, listing.body
    );
    listing
        .member("scopes")
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .find(|item| item.get("scopeId").and_then(Value::as_str) == Some(scope_id))
        .and_then(|item| item.get("status"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// RULE: the create answers with the non-terminal status, and the first read after
/// it answers with the terminal one — for every shape of scope, through every
/// reader, with nothing waited for in between.
#[tokio::test]
async fn the_first_read_after_a_create_reports_the_terminal_status() {
    for row in rows() {
        // A store per row: the account holds one scope per Region, and each row is
        // about one freshly created scope.
        let emulator = Emulator::new_in(row.region);
        let created = emulator.create_scope(row.body.clone()).await;
        assert_eq!(
            created.status, 200,
            "case {:?}: the scope must be created, got {} with body {}",
            row.case, created.status, created.body
        );
        assert_eq!(
            created.text("status"),
            CREATE_STATUS,
            "case {:?}: the create reports {CREATE_STATUS}, got {:?}",
            row.case,
            created.text("status")
        );
        let scope_id = created.text("scopeId");

        // The very first probe a caller makes, with no wait of any kind before it.
        let first = emulator.get_scope(&scope_id).await;
        assert_eq!(
            first.status, 200,
            "case {:?}: the scope must be readable, got {} with body {}",
            row.case, first.status, first.body
        );
        assert_eq!(
            first.text("status"),
            SETTLED_STATUS,
            "case {:?}: the first read after the create reports {SETTLED_STATUS}, got {:?}",
            row.case,
            first.text("status")
        );

        // The other readers of the same record agree with it: the listing's summary,
        // and the `@idempotent` replay of the create for a row that carries a token.
        assert_eq!(
            listed_status(&emulator, &scope_id).await,
            SETTLED_STATUS,
            "case {:?}: the listing reports the status the record holds",
            row.case
        );
        if row.body.get("clientToken").is_some() {
            let replay = emulator.create_scope(row.body.clone()).await;
            assert_eq!(
                replay.text("scopeId"),
                scope_id,
                "case {:?}: the replay answers with the scope the token minted, got {:?}",
                row.case,
                replay.text("scopeId")
            );
            assert_eq!(
                replay.text("status"),
                SETTLED_STATUS,
                "case {:?}: the replay reports the status the record now holds, got {:?}",
                row.case,
                replay.text("status")
            );
        }

        // A read never moves anything: the next reader sees the same body.
        let again = emulator.get_scope(&scope_id).await;
        assert_eq!(
            again.body, first.body,
            "case {:?}: two reads of one scope must answer the same body, got {} then {}",
            row.case, first.body, again.body
        );
    }
}

/// Assert `answer` is the modelled in-use refusal, whole: status, class and message.
fn assert_in_use(case: &str, answer: &Answer) {
    assert_eq!(
        answer.status, 400,
        "case {case:?}: expected HTTP 400 for a scope still referenced, got {} with body {}",
        answer.status, answer.body
    );
    assert!(
        answer.is_error("ValidationException"),
        "case {case:?}: expected ValidationException, got {:?} / body {}",
        answer.error_type,
        answer.body
    );
    assert_eq!(
        answer.sentence(),
        SCOPE_IN_USE,
        "case {case:?}: expected the fixed in-use wording, got {:?}",
        answer.sentence()
    );
}

/// RULE, end to end: every step a client runs over a scope it has just created is
/// reachable from that scope's own reads, so a client that probes once and then acts
/// gets all the way through — the settled status, a monitor referencing it, the
/// refusal that monitor earns the delete, and the delete once the reference is gone.
///
/// Nothing here waits for the clock: each row's single probe stands in for a poller
/// whose budget is shorter than any span the host might take.
#[tokio::test]
async fn one_probe_is_enough_to_act_on_a_freshly_created_scope() {
    for (case, monitor_name, monitor_body) in [
        (
            "a VPC-local monitor",
            "one-probe-vpc",
            json!({ "localResources": [{ "type": "AWS::EC2::VPC", "identifier": "vpc-0a1b2c3d" }] }),
        ),
        (
            "a Region-wide monitor with remote resources and tags",
            "one-probe-region",
            json!({
                "localResources": [{ "type": "AWS::Region", "identifier": REGION }],
                "remoteResources": [{ "type": "AWS::AWSService", "identifier": "S3" }],
                "tags": { "team": "net" }
            }),
        ),
    ] {
        let emulator = Emulator::new();
        let created = emulator
            .create_scope(json!({ "targets": targets(&[("555555555555", REGION)]) }))
            .await;
        assert_eq!(
            created.status, 200,
            "case {case:?}: the scope must be created, got {} with body {}",
            created.status, created.body
        );
        let scope_id = created.text("scopeId");
        let scope_arn = created.text("scopeArn");

        // One probe, and the caller may proceed.
        let probe = emulator.get_scope(&scope_id).await;
        assert_eq!(
            probe.text("status"),
            SETTLED_STATUS,
            "case {case:?}: one probe must be enough to observe {SETTLED_STATUS}, got {:?}",
            probe.text("status")
        );

        let mut body = monitor_body.clone();
        body["monitorName"] = json!(monitor_name);
        body["scopeArn"] = json!(scope_arn);
        let monitor = emulator.create_monitor(body).await;
        assert_eq!(
            monitor.status, 200,
            "case {case:?}: the monitor over the settled scope must be created, got {} with \
             body {}",
            monitor.status, monitor.body
        );

        // The referenced scope is not deletable, and the refusal leaves it settled.
        assert_in_use(case, &emulator.delete_scope(&scope_id).await);
        let after_refusal = emulator.get_scope(&scope_id).await;
        assert_eq!(
            after_refusal.text("status"),
            SETTLED_STATUS,
            "case {case:?}: the refused delete must leave the scope {SETTLED_STATUS}, got {:?}",
            after_refusal.text("status")
        );

        // With the reference gone the same delete succeeds, and the scope is gone for
        // the next reader.
        assert_eq!(
            emulator.delete_monitor(monitor_name).await.status,
            200,
            "case {case:?}: the monitor must delete"
        );
        let deleted = emulator.delete_scope(&scope_id).await;
        assert_eq!(
            deleted.status, 200,
            "case {case:?}: with no monitor left the delete must succeed, got {} with body {}",
            deleted.status, deleted.body
        );
        let gone = emulator.get_scope(&scope_id).await;
        assert_eq!(
            gone.status, 404,
            "case {case:?}: the deleted scope must be gone, got {} with body {}",
            gone.status, gone.body
        );
        assert!(
            gone.is_error("ResourceNotFoundException"),
            "case {case:?}: expected ResourceNotFoundException, got {:?} / body {}",
            gone.error_type,
            gone.body
        );
    }
}
