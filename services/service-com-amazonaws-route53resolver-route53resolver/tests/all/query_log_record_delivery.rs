// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the RECORD a Resolver query logging configuration delivers
//! for a query asked inside a VPC it is associated with.
//!
//! RULE: a query the Resolver of a VPC answered is recorded, once, in every query
//! logging configuration whose association with THAT VPC is in force, into the
//! CloudWatch Logs log group the configuration's `DestinationArn` names, in a
//! stream named after the VPC — carrying the question as the client asked it (the
//! name fully qualified, the type, the class), the response code it was answered
//! with, the answer section in the order the client read it, the address and the
//! resource the query came from and, for a query a DNS Firewall rule reaching that
//! VPC matched, that rule's action, rule group and domain list. A query asked in
//! ANOTHER VPC, and one asked when no association of the configuration is in force,
//! is recorded in that destination not at all.
//!
//! The tables span what the rule generalises over: the form the name was asked in
//! (relative and fully qualified), the type asked about, the response code, how
//! many records the answer section carries and of which types, the address and the
//! resource inside the VPC the query came from, which VPC it was asked in, how many
//! configurations are recording, and whether a firewall rule matched the name —
//! and, for a matched rule, the action it took.
//!
//! The control plane is driven over the wire the service actually speaks (awsJson1_1,
//! `POST /` with `X-Amz-Target: Route53Resolver.<OperationName>`), and what was
//! delivered is read back through CloudWatch Logs' OWN API (`FilterLogEvents`,
//! `DescribeLogStreams`), so a record counts as delivered only when the service that
//! owns the destination reports it. The query itself is handed to the Resolver data
//! plane through the one register the components that CARRY an in-VPC query reach it
//! by (`service_common::vpc_private_dns`) — the same seam a running function's
//! datagram arrives through.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use service_com_amazonaws_route53resolver_route53resolver::state::{
    QUERY_LOG_CONFIG_ASSOCIATION_STATUS_ACTIVE, QUERY_LOG_CONFIG_STATUS_CREATED,
};
use service_common::vpc_private_dns::{
    InVpcQuerySource, LoggedAnswer, LoggedQuery, VpcPrivateDnsPlane, CLASS_INTERNET, PROTOCOL_UDP,
    SOURCE_ID_INSTANCE,
};
use smithy_server_runtime::MultiServiceRouter;

use super::harness::{
    call, emulator_with_logs_on, ok, parse_time, settled_association, settled_rule_group,
    string_member, Emulator, ACCOUNT, REGION,
};

/// How long the polls below wait before they look again, and how long they keep
/// looking before they give up: generous, so how fast the host runs never decides
/// an outcome. Every wait is for the CONDITION a call reports, never for a span of
/// the clock.
const POLL_INTERVAL: Duration = Duration::from_millis(10);
/// See [`POLL_INTERVAL`].
const SETTLE_DEADLINE: Duration = Duration::from_secs(60);

/// The two VPCs of the account these suites ask queries in: one whose queries a
/// configuration records, and a second one with a configuration of its own, so a
/// record delivered for one VPC is never delivered for the other.
const VPC: &str = "vpc-0a1b2c3d4e5f60001";
/// See [`VPC`].
const OTHER_VPC: &str = "vpc-0a1b2c3d4e5f60002";

/// One question asked inside a VPC and already answered, as the component that
/// carried it states it.
struct Question {
    case: &'static str,
    /// The name as the client asked it — relative or fully qualified.
    asked: &'static str,
    /// The type asked about, as a record of the query names it.
    record_type: &'static str,
    /// The response code the client was answered with.
    response_code: &'static str,
    /// The answer section as `(value, type)`, in the order the client read it.
    answers: &'static [(&'static str, &'static str)],
}

/// The questions the first case asks. The rows differ along the form of the name,
/// the type asked about, the response code and the answer section: a name answered
/// with one address, the same name spelled fully qualified, a name no zone of the
/// VPC holds, an IPv6 question answered with two records, a reverse question
/// answered with a name, an alias answered through the record it resolves to, and a
/// question nothing answered at all.
const QUESTIONS: &[Question] = &[
    Question {
        case: "a name answered with one address",
        asked: "db.svc.internal",
        record_type: "A",
        response_code: "NOERROR",
        answers: &[("10.0.1.9", "A")],
    },
    Question {
        case: "the same name asked fully qualified",
        asked: "db.svc.internal.",
        record_type: "A",
        response_code: "NOERROR",
        answers: &[("10.0.1.9", "A")],
    },
    Question {
        case: "a name no zone of the VPC holds",
        asked: "absent.svc.internal",
        record_type: "A",
        response_code: "NXDOMAIN",
        answers: &[],
    },
    Question {
        case: "an IPv6 question answered with two records",
        asked: "six.svc.internal",
        record_type: "AAAA",
        response_code: "NOERROR",
        answers: &[("2001:db8::1", "AAAA"), ("2001:db8::2", "AAAA")],
    },
    Question {
        case: "a reverse question answered with a name",
        asked: "9.1.0.10.in-addr.arpa",
        record_type: "PTR",
        response_code: "NOERROR",
        answers: &[("ip-10-0-1-9.svc.internal.", "PTR")],
    },
    Question {
        case: "an alias answered through the record it resolves to",
        asked: "alias.svc.internal",
        record_type: "A",
        response_code: "NOERROR",
        answers: &[("db.svc.internal.", "CNAME"), ("10.0.1.9", "A")],
    },
    Question {
        case: "a question nothing answered",
        asked: "forwarded.svc.internal",
        record_type: "A",
        response_code: "SERVFAIL",
        answers: &[],
    },
];

/// The emulator a case drives, and the engine its services share — which is what
/// the Resolver data plane is reached through.
struct Fixture {
    emulator: Emulator,
    engine: Arc<engine::InMemoryEngine>,
}

impl Fixture {
    /// A fresh emulator with this service and the account's own CloudWatch Logs
    /// service on one engine, holding the two VPCs the cases ask queries in.
    fn new() -> Self {
        let engine = Arc::new(engine::InMemoryEngine::new());
        let emulator = emulator_with_logs_on(Arc::clone(&engine));
        emulator.hold_vpcs([VPC, OTHER_VPC]);
        Self { emulator, engine }
    }

    /// Hand one answered query to the Resolver data plane of `vpc`, as the
    /// component that carried it does: the question, the response code, the answer
    /// section, the address it came from and the resource of the account that
    /// address belongs to.
    fn asked_in(&self, vpc: &str, source_ip: &str, instance: &str, question: &Question) {
        let plane = VpcPrivateDnsPlane::of(&*self.engine)
            .expect("the in-memory engine carries the register of the Resolver data plane");
        let no_groups: [String; 0] = [];
        let source = InVpcQuerySource {
            vpc_id: vpc,
            source_ip,
            security_group_ids: &no_groups,
        };
        let answers: Vec<LoggedAnswer> = question
            .answers
            .iter()
            .map(|(rdata, record_type)| LoggedAnswer {
                rdata: (*rdata).to_string(),
                record_type: (*record_type).to_string(),
                class: CLASS_INTERNET.to_string(),
            })
            .collect();
        let source_ids = [(SOURCE_ID_INSTANCE, instance)];
        plane.log_query(
            &source,
            &LoggedQuery {
                name: question.asked,
                record_type: question.record_type,
                class: CLASS_INTERNET,
                response_code: question.response_code,
                answers: &answers,
                transport: PROTOCOL_UDP,
                source_ids: &source_ids,
            },
        );
    }
}

/// The ARN of the log group `group` in [`REGION`], as a `DestinationArn` names a
/// CloudWatch Logs destination — with the log-stream wildcard that names every
/// stream of the group.
fn log_group_arn(group: &str) -> String {
    format!("arn:aws:logs:{REGION}:{ACCOUNT}:log-group:{group}:*")
}

/// One CloudWatch Logs call that must be served, as its parsed body.
async fn logs_ok(router: &MultiServiceRouter, operation: &str, body: Value) -> Value {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("Logs_20140328.{operation}"))
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDTESTONLY/20261021/{REGION}/logs/aws4_request, \
                 SignedHeaders=host;x-amz-date, Signature=not-verified-in-this-test"
            ),
        )
        .body(bytes::Bytes::from(
            serde_json::to_vec(&body).expect("the request body serializes"),
        ))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed: Value = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    assert_eq!(
        status, 200,
        "CloudWatch Logs {operation} must be served, got {status}: {parsed}"
    );
    parsed
}

/// Create the log group `group` through CloudWatch Logs' own API and answer the
/// ARN a `DestinationArn` names it by.
async fn log_group_destination(router: &MultiServiceRouter, group: &str) -> String {
    logs_ok(router, "CreateLogGroup", json!({ "logGroupName": group })).await;
    log_group_arn(group)
}

/// Every record the log group `group` holds: the events `FilterLogEvents` reports,
/// each event's message parsed as the JSON object a query log record is — a message
/// that is no such object fails here rather than reading to a caller as no record
/// at all.
async fn delivered(router: &MultiServiceRouter, group: &str) -> Vec<Value> {
    let filtered = logs_ok(router, "FilterLogEvents", json!({ "logGroupName": group })).await;
    filtered
        .get("events")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|event| {
            let message = event
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or_else(|| panic!("an event of {group} carries a message, got {event}"));
            serde_json::from_str::<Value>(message).unwrap_or_else(|error| {
                panic!("a record delivered into {group} is a JSON object, got {message:?}: {error}")
            })
        })
        .collect()
}

/// The streams the log group `group` holds, by name, as `DescribeLogStreams`
/// reports them.
async fn stream_names(router: &MultiServiceRouter, group: &str) -> Vec<String> {
    let described = logs_ok(router, "DescribeLogStreams", json!({ "logGroupName": group })).await;
    described
        .get("logStreams")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|stream| string_member(stream, "logStreamName"))
        .collect()
}

/// Create one query logging configuration delivering to `destination_arn`,
/// associate it with `vpc`, and answer its id once the configuration and the
/// association both report they are in force.
async fn recording(
    emulator: &Emulator,
    name: &str,
    destination_arn: &str,
    vpc: &str,
) -> (String, String) {
    let created = ok(
        emulator,
        "CreateResolverQueryLogConfig",
        json!({
            "CreatorRequestId": format!("req-{name}"),
            "Name": name,
            "DestinationArn": destination_arn,
        }),
    )
    .await;
    let config = string_member(
        created
            .get("ResolverQueryLogConfig")
            .unwrap_or_else(|| panic!("the create answers a configuration, got {created}")),
        "Id",
    );
    let made = ok(
        emulator,
        "AssociateResolverQueryLogConfig",
        json!({ "ResolverQueryLogConfigId": config.clone(), "ResourceId": vpc }),
    )
    .await;
    let association = string_member(
        made.get("ResolverQueryLogConfigAssociation")
            .unwrap_or_else(|| panic!("the associate answers an association, got {made}")),
        "Id",
    );
    in_force(emulator, &config, &association, name).await;
    (config, association)
}

/// Look again until the configuration `config` and its association `association`
/// both report the status they are in force under — the CONDITION each of them
/// reports, never a span of the clock.
async fn in_force(router: &MultiServiceRouter, config: &str, association: &str, case: &str) {
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        let read = ok(
            router,
            "GetResolverQueryLogConfig",
            json!({ "ResolverQueryLogConfigId": config }),
        )
        .await;
        let config_status = string_member(
            read.get("ResolverQueryLogConfig")
                .unwrap_or_else(|| panic!("case {case:?}: the read answers a configuration")),
            "Status",
        );
        let read = ok(
            router,
            "GetResolverQueryLogConfigAssociation",
            json!({ "ResolverQueryLogConfigAssociationId": association }),
        )
        .await;
        let association_status = string_member(
            read.get("ResolverQueryLogConfigAssociation")
                .unwrap_or_else(|| panic!("case {case:?}: the read answers an association")),
            "Status",
        );
        if config_status == QUERY_LOG_CONFIG_STATUS_CREATED
            && association_status == QUERY_LOG_CONFIG_ASSOCIATION_STATUS_ACTIVE
        {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the configuration and its association must come into force, \
             they report {config_status:?} and {association_status:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The one record of `group` whose query came from `source_ip`, with the case
/// reported when the destination holds no such record.
async fn record_from(
    router: &MultiServiceRouter,
    group: &str,
    source_ip: &str,
    case: &str,
) -> Value {
    let records = delivered(router, group).await;
    let mut matching = records
        .iter()
        .filter(|record| record.get("srcaddr").and_then(Value::as_str) == Some(source_ip));
    let found = matching.next().cloned().unwrap_or_else(|| {
        panic!(
            "case {case:?}: expected a record of the query from {source_ip:?} in {group}, \
             got {records:?}"
        )
    });
    assert!(
        matching.next().is_none(),
        "case {case:?}: a query is recorded ONCE in a destination, got {records:?}"
    );
    found
}

/// The name as a record states the name that was asked for: fully qualified,
/// whether or not the question spelled the root label.
fn fully_qualified(asked: &str) -> String {
    if asked.ends_with('.') {
        asked.to_string()
    } else {
        format!("{asked}.")
    }
}

/// The answer section as a record carries it: one entry per record of the answer,
/// in the order the client read it.
fn answer_section(question: &Question) -> Value {
    Value::Array(
        question
            .answers
            .iter()
            .map(|(rdata, record_type)| {
                json!({ "Rdata": rdata, "Type": record_type, "Class": CLASS_INTERNET })
            })
            .collect(),
    )
}

/// A query answered inside a VPC is recorded in the destination of the
/// configuration recording THAT VPC's queries, carrying the question, the response
/// code, the answer section and where the query came from — and in no other
/// configuration's destination.
#[tokio::test]
async fn an_answered_query_is_recorded_in_the_destination_of_its_own_vpcs_configuration() {
    let fixture = Fixture::new();
    let group = "/aws/route53resolver/own-vpc";
    let other_group = "/aws/route53resolver/other-vpc";
    let destination = log_group_destination(&fixture.emulator, group).await;
    let other_destination = log_group_destination(&fixture.emulator, other_group).await;
    recording(&fixture.emulator, "own-vpc", &destination, VPC).await;
    recording(&fixture.emulator, "other-vpc", &other_destination, OTHER_VPC).await;

    for (index, question) in QUESTIONS.iter().enumerate() {
        let case = question.case;
        // The address and the resource the query came from differ per row, so each
        // record is addressed by the query that produced it.
        let source_ip = format!("10.0.1.{}", 20 + index);
        let instance = format!("i-{:017x}", 0x5eed + index);
        fixture.asked_in(VPC, &source_ip, &instance, question);

        let record = record_from(&fixture.emulator, group, &source_ip, case).await;
        assert_eq!(
            record.get("query_name").and_then(Value::as_str),
            Some(fully_qualified(question.asked).as_str()),
            "case {case:?}: expected the name asked for, fully qualified, got {record}"
        );
        assert_eq!(
            record.get("query_type").and_then(Value::as_str),
            Some(question.record_type),
            "case {case:?}: expected the type asked about, got {record}"
        );
        assert_eq!(
            record.get("query_class").and_then(Value::as_str),
            Some(CLASS_INTERNET),
            "case {case:?}: expected the class the question was asked in, got {record}"
        );
        assert_eq!(
            record.get("rcode").and_then(Value::as_str),
            Some(question.response_code),
            "case {case:?}: expected the response code the client was answered with, got {record}"
        );
        assert_eq!(
            record.get("answers"),
            Some(&answer_section(question)),
            "case {case:?}: expected the answer section the client read, got {record}"
        );
        assert_eq!(
            record.get("vpc_id").and_then(Value::as_str),
            Some(VPC),
            "case {case:?}: expected the VPC the query was asked in, got {record}"
        );
        assert_eq!(
            record.get("srcids").and_then(|ids| ids.get("instance")),
            Some(&Value::String(instance.clone())),
            "case {case:?}: expected the resource the query came from, got {record}"
        );
        assert_eq!(
            record.get("transport").and_then(Value::as_str),
            Some("UDP"),
            "case {case:?}: expected the transport the query was carried over, got {record}"
        );
        assert_eq!(
            record.get("region").and_then(Value::as_str),
            Some(REGION),
            "case {case:?}: expected the Region the destination is in, got {record}"
        );
        assert_eq!(
            record.get("account_id").and_then(Value::as_str),
            Some(ACCOUNT),
            "case {case:?}: expected the account the configuration belongs to, got {record}"
        );
        let version = record
            .get("version")
            .and_then(Value::as_str)
            .unwrap_or_default();
        assert!(
            !version.is_empty(),
            "case {case:?}: a record states the version of the record format, got {record}"
        );
        // A record states WHEN the query was asked, as an instant and not as text
        // this suite writes out: it is parsed rather than compared.
        let _asked_at = parse_time(
            case,
            "query_timestamp",
            record
                .get("query_timestamp")
                .and_then(Value::as_str)
                .unwrap_or_default(),
        );
        assert!(
            record.get("firewall_rule_action").is_none(),
            "case {case:?}: a query no firewall rule matched names no rule, got {record}"
        );
    }

    // The queries were asked in ONE of the two VPCs, so the configuration of the
    // other one recorded none of them.
    let other = delivered(&fixture.emulator, other_group).await;
    assert!(
        other.is_empty(),
        "expected the configuration of {OTHER_VPC} to record none of the queries asked in \
         {VPC}, got {other:?}"
    );
    assert_eq!(
        stream_names(&fixture.emulator, group).await,
        vec![VPC.to_string()],
        "expected the records to be delivered into one stream named after the VPC the queries \
         were asked in"
    );
}

/// One rule of the table below: the action the rule that matches the name takes,
/// and the name a query asks for.
struct Matching {
    case: &'static str,
    /// The `Action` the rule states, or `None` for a name no domain list covers.
    action: Option<&'static str>,
    /// The name the query asks for.
    asked: &'static str,
    /// The entry the rule's domain list holds, for a row whose name is covered.
    entry: Option<&'static str>,
    /// The priority the rule holds in its group, unique per rule
    /// (`CreateFirewallRule$Priority`).
    priority: i64,
}

/// A record of a query a DNS Firewall rule reaching the VPC matched names that
/// rule's action, its rule group and the domain list it matched against — which is
/// the only evidence a rule that changes no answer leaves — and a query no rule
/// matched names no rule at all.
///
/// The rows span the actions that leave the answer alone (`ALERT`, `ALLOW`), the
/// form a domain list entry takes (a plain domain and the wildcard form that covers
/// every name under one), and a name no list of the group covers.
#[tokio::test]
async fn a_matched_firewall_rule_is_named_in_the_record_of_the_query_it_decided() {
    let rows = [
        Matching {
            case: "an ALERT rule matching the name itself",
            action: Some("ALERT"),
            asked: "alerted.svc.internal",
            entry: Some("alerted.svc.internal"),
            priority: 100,
        },
        Matching {
            case: "an ALLOW rule matching the name under a wildcard entry",
            action: Some("ALLOW"),
            asked: "under.allowed.svc.internal",
            entry: Some("*.allowed.svc.internal"),
            priority: 200,
        },
        Matching {
            case: "a name no domain list of the group covers",
            action: None,
            asked: "unlisted.svc.internal",
            entry: None,
            priority: 300,
        },
    ];

    let fixture = Fixture::new();
    let group_name = "/aws/route53resolver/firewall-annotated";
    let destination = log_group_destination(&fixture.emulator, group_name).await;
    recording(&fixture.emulator, "annotated", &destination, VPC).await;

    let rule_group = ok(
        &fixture.emulator,
        "CreateFirewallRuleGroup",
        json!({ "CreatorRequestId": "req-annotated", "Name": "annotated" }),
    )
    .await;
    let rule_group = string_member(
        rule_group
            .get("FirewallRuleGroup")
            .unwrap_or_else(|| panic!("the create answers a rule group, got {rule_group}")),
        "Id",
    );

    // One domain list per row that states an entry, holding that entry alone, and
    // one rule per list taking the row's action.
    let mut lists: Vec<Option<String>> = Vec::new();
    for row in &rows {
        let Some(entry) = row.entry else {
            lists.push(None);
            continue;
        };
        let created = ok(
            &fixture.emulator,
            "CreateFirewallDomainList",
            json!({
                "CreatorRequestId": format!("req-list-{}", row.priority),
                "Name": format!("list-{}", row.priority),
            }),
        )
        .await;
        let list = string_member(
            created
                .get("FirewallDomainList")
                .unwrap_or_else(|| panic!("the create answers a domain list, got {created}")),
            "Id",
        );
        ok(
            &fixture.emulator,
            "UpdateFirewallDomains",
            json!({
                "FirewallDomainListId": list.clone(),
                "Operation": "ADD",
                "Domains": [entry],
            }),
        )
        .await;
        ok(
            &fixture.emulator,
            "CreateFirewallRule",
            json!({
                "CreatorRequestId": format!("req-rule-{}", row.priority),
                "FirewallRuleGroupId": rule_group.clone(),
                "FirewallDomainListId": list.clone(),
                "Name": format!("rule-{}", row.priority),
                "Priority": row.priority,
                "Action": row.action.expect("a row with an entry states an action"),
            }),
        )
        .await;
        lists.push(Some(list));
    }

    let associated = ok(
        &fixture.emulator,
        "AssociateFirewallRuleGroup",
        json!({
            "CreatorRequestId": "req-annotated-association",
            "FirewallRuleGroupId": rule_group.clone(),
            "VpcId": VPC,
            "Priority": 101,
            "Name": "annotated-association",
        }),
    )
    .await;
    let association = string_member(
        associated
            .get("FirewallRuleGroupAssociation")
            .unwrap_or_else(|| panic!("the associate answers an association, got {associated}")),
        "Id",
    );
    settled_rule_group(&fixture.emulator, &rule_group, "the annotating rule group").await;
    settled_association(&fixture.emulator, &association, "the annotating association").await;

    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let source_ip = format!("10.0.2.{}", 20 + index);
        let instance = format!("i-{:017x}", 0xf1ee + index);
        let question = Question {
            case,
            asked: row.asked,
            record_type: "A",
            response_code: "NOERROR",
            answers: &[],
        };
        fixture.asked_in(VPC, &source_ip, &instance, &question);

        let record = record_from(&fixture.emulator, group_name, &source_ip, case).await;
        assert_eq!(
            record.get("firewall_rule_action").and_then(Value::as_str),
            row.action,
            "case {case:?}: expected the action of the rule that decided the query, got {record}"
        );
        let expected_group = row.action.map(|_| rule_group.clone());
        assert_eq!(
            record
                .get("firewall_rule_group_id")
                .and_then(Value::as_str)
                .map(str::to_string),
            expected_group,
            "case {case:?}: expected the rule group of the rule that matched, got {record}"
        );
        assert_eq!(
            record
                .get("firewall_domain_list_id")
                .and_then(Value::as_str)
                .map(str::to_string),
            lists[index].clone(),
            "case {case:?}: expected the domain list the rule matched against, got {record}"
        );
    }
}

/// A destination takes a record only while an association of its configuration with
/// the VPC is in force: once the VPC is disassociated, a query asked in it is
/// recorded there no more, while the records already delivered stay.
#[tokio::test]
async fn a_query_is_recorded_only_while_an_association_is_in_force() {
    let fixture = Fixture::new();
    let group = "/aws/route53resolver/while-associated";
    let destination = log_group_destination(&fixture.emulator, group).await;
    let (config, association) =
        recording(&fixture.emulator, "while-associated", &destination, VPC).await;

    let before = Question {
        case: "asked while the association is in force",
        asked: "recorded.svc.internal",
        record_type: "A",
        response_code: "NOERROR",
        answers: &[("10.0.1.9", "A")],
    };
    fixture.asked_in(VPC, "10.0.3.20", "i-0000000000000beef", &before);
    let recorded = record_from(
        &fixture.emulator,
        group,
        "10.0.3.20",
        "asked while the association is in force",
    )
    .await;
    assert_eq!(
        recorded.get("query_name").and_then(Value::as_str),
        Some("recorded.svc.internal."),
        "expected the query asked while the association was in force to be recorded, \
         got {recorded}"
    );

    ok(
        &fixture.emulator,
        "DisassociateResolverQueryLogConfig",
        json!({ "ResolverQueryLogConfigId": config, "ResourceId": VPC }),
    )
    .await;
    // The disassociation is settled when the association reports nothing in force
    // any more — the CONDITION, never a span of the clock.
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        let (status, read) = call(
            &fixture.emulator,
            "GetResolverQueryLogConfigAssociation",
            json!({ "ResolverQueryLogConfigAssociationId": association.clone() }),
        )
        .await;
        let reported = read
            .get("ResolverQueryLogConfigAssociation")
            .map(|association| string_member(association, "Status"))
            .unwrap_or_default();
        if status != 200 || reported != QUERY_LOG_CONFIG_ASSOCIATION_STATUS_ACTIVE {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the disassociated association must stop reporting it is in force, it reports \
             {reported:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }

    let after = Question {
        case: "asked once the VPC is disassociated",
        asked: "unrecorded.svc.internal",
        record_type: "A",
        response_code: "NOERROR",
        answers: &[("10.0.1.9", "A")],
    };
    fixture.asked_in(VPC, "10.0.3.21", "i-0000000000000cafe", &after);
    let records = delivered(&fixture.emulator, group).await;
    let names: Vec<&str> = records
        .iter()
        .filter_map(|record| record.get("query_name").and_then(Value::as_str))
        .collect();
    assert_eq!(
        names,
        vec!["recorded.svc.internal."],
        "expected the destination to keep the record delivered while the association was in \
         force and to take none after it, got {records:?}"
    );
}
