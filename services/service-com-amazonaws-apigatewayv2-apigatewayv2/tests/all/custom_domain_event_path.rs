// SPDX-License-Identifier: CC0-1.0

//! The PATH a Lambda proxy event reports for a request served through a CUSTOM DOMAIN NAME.
//!
//! The rule every row below holds the data plane to, one level above the recorded case (one
//! two-segment api mapping key, one named stage, one payload-format-`1.0` integration, one
//! request):
//!
//! > **For a request served through a custom domain name, the path a proxy event reports —
//! > `path` and `requestContext.path` under payload format `1.0`, `rawPath` and
//! > `requestContext.http.path` under `2.0` — is the path the CLIENT addressed that name at:
//! > the base path of the selection INCLUDED, and no stage segment at all, since no client of
//! > such a name ever writes one. What the base path decides is WHICH api and stage answer —
//! > the `ApiMappingKey` of the mapping the path begins with, or the base path a routing rule
//! > matched — and the path left under it is what the api matches a route key against, so the
//! > selection consumes the base path for the selection alone and the request path a handler
//! > is handed stays the one the client asked for.**
//!
//! Why it matters: a function behind a custom domain name rebuilds absolute URLs out of that
//! path (redirects, `Location`, links, pagination cursors), re-routes on it (every framework
//! adapter), and logs and meters it. A path with the base path cut out of it, or with a stage
//! segment the client never sent, is a path AWS never delivers, so a function ported from AWS
//! routes to the wrong handler or emits links that 404.
//!
//! The payload documents are modelled nowhere in this service's model, so the member names and
//! this reading are recorded behaviour; what IS modelled is the selection the base path drives
//! (`ApiMapping$ApiMappingKey`, "the API mapping key", and
//! `RoutingRuleActionInvokeApi$StripBasePath`, the setting that says whether the matched base
//! path is removed from the path the api is given).
//!
//! The rows differ along what the rule generalises over: the payload format version (both
//! values `Integration$PayloadFormatVersion` admits for a Lambda proxy integration), the
//! mapping key (none, one segment, two segments), the stage the mapping names (a named one and
//! the one that serves an api's root), the path under the key (a nested path, the key itself,
//! the domain's own root, a trailing separator, a percent-escaped segment), a query string, and
//! the THREE front doors one custom domain name is reached at — the address the record
//! publishes, the name as the `Host` of a request made at this emulator's own endpoint, and the
//! name carried in the reserved path namespace — because the address a request arrives at
//! cannot change the path it reports. The second test spans the ROUTING RULE half of the same
//! front door, with `stripBasePath` both off and on.
//!
//! Nothing asserted here is a value this emulator filled in: every row is answered by a
//! FUNCTION that ran, which reports the event members it was handed.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::custom_domain_mapping_invoke::{
    control, given_domain_name, given_domain_name_in_mode, given_mapping, request_as,
};
use crate::http_api_backend_dispatch::{
    emulator_with_lambda, given_api, given_function, lambda_integration,
};
use crate::websocket_handshake_data_plane::send;

/// The emulator's own endpoint: the address a client configured with one endpoint URL dials.
const EMULATOR_ENDPOINT: &str = "127.0.0.1:9297";

/// The reserved path namespace a client carries a host it cannot resolve in.
const NAMESPACE: &str = "_aws";

/// The status a request a statement of the record answers is served with: the function's own.
const SERVED: u16 = 200;

/// The `RoutingMode` the rule table's record is created in
/// (`smithy_query(query="shape", shape="RoutingMode")`).
const ROUTING_RULE_ONLY: &str = "ROUTING_RULE_ONLY";

/// The handler every row is answered by: it reports the path members of the event it was handed
/// in EITHER payload format — the `1.0` event states the path on itself and under
/// `requestContext`, the `2.0` event as `rawPath` and under `requestContext.http` — beside the
/// `pathParameters` the matched route captured, which is what the path the api was GIVEN is
/// visible through.
const REPORT_PATH: &str = "import json\n\
     def lambda_handler(event, context):\n\
     \x20   context_of = event.get('requestContext') or {}\n\
     \x20   http = context_of.get('http') or {}\n\
     \x20   return {\n\
     \x20       'statusCode': 200,\n\
     \x20       'headers': {'content-type': 'application/json'},\n\
     \x20       'body': json.dumps({\n\
     \x20           'version': event.get('version'),\n\
     \x20           'stage': context_of.get('stage'),\n\
     \x20           'path': event.get('path') or event.get('rawPath'),\n\
     \x20           'contextPath': context_of.get('path') or http.get('path'),\n\
     \x20           'proxy': (event.get('pathParameters') or {}).get('proxy'),\n\
     \x20           'query': event.get('rawQueryString'),\n\
     \x20       }),\n\
     \x20   }\n";

/// The route key both apis declare: the greedy remainder, so `pathParameters.proxy` reports the
/// whole path the api was given to match. A greedy variable stands for one segment or more, so
/// each api declares the `$default` catch-all beside it ([`given_default_route`]) for the paths
/// that leave NO segment under the base path — the key itself, and the domain's own root.
const PROXY_ROUTE: &str = "ANY /{proxy+}";

/// Declare the `$default` catch-all on `api_id` too, over the integration the api already
/// carries, so a request that leaves no segment under the base path matches a route of the api
/// and is answered by the same function.
async fn given_default_route(emulator: &MultiServiceRouter, case: &str, api_id: &str) {
    let (status, listed) = control(
        emulator,
        "GET",
        &format!("/v2/apis/{api_id}/integrations"),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetIntegrations answered {status} {listed}"
    );
    let integration_id = listed
        .pointer("/items/0/integrationId")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: the api carries no integration: {listed}"))
        .to_string();
    let (status, created) = control(
        emulator,
        "POST",
        &format!("/v2/apis/{api_id}/routes"),
        Some(json!({
            "routeKey": "$default",
            "target": format!("integrations/{integration_id}")
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: CreateRoute answered {status} {created}"
    );
}

/// One row of the mapping table: the path a client asks the domain name for, and what the
/// function must report for it.
struct Row {
    case: &'static str,
    /// The path and query the client sends, exactly as written.
    path: &'static str,
    /// The payload format the serving integration carries, which the event states as its
    /// `version`.
    version: &'static str,
    /// The stage the selected mapping names.
    stage: &'static str,
    /// The path the event must report, in both of the members that carry it.
    reported: &'static str,
    /// The remainder the matched route captured: the path the api was GIVEN, which is what the
    /// base path was consumed for.
    proxy: &'static str,
}

/// What one answer reports, read off the function's own body.
fn reported(answer: &Value, member: &str) -> String {
    answer
        .get(member)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_custom_domain_names_api_mapping_key_stays_in_the_path_the_event_reports() {
    let case = "two payload formats mapped onto one custom domain name";
    let (emulator, engine) = emulator_with_lambda();
    let function = given_function(&emulator, &engine, case, "domain-event-path", REPORT_PATH).await;
    // The api a payload-format-`1.0` integration serves, on a NAMED stage: the recorded shape.
    let (one_zero, _) = given_api(
        &emulator,
        case,
        lambda_integration(&function, "1.0"),
        PROXY_ROUTE,
        json!({ "stageName": "prod", "autoDeploy": true }),
    )
    .await;
    // And one a payload-format-`2.0` integration serves, on the stage that serves an api's
    // root, so the same reading is held for both documents and both kinds of stage.
    let (two_zero, _) = given_api(
        &emulator,
        case,
        lambda_integration(&function, "2.0"),
        PROXY_ROUTE,
        json!({ "stageName": "$default", "autoDeploy": true }),
    )
    .await;

    let domain = "events.api.example.com";
    let authority = given_domain_name(&emulator, case, domain).await;
    given_default_route(&emulator, case, &one_zero).await;
    given_default_route(&emulator, case, &two_zero).await;
    // A two-segment key, a one-segment key, and the mapping carrying NO key — which answers
    // every path the others do not claim, here onto a NAMED stage, so a row proves no stage
    // segment reaches the event however the mapping was written.
    given_mapping(&emulator, case, domain, &one_zero, "prod", Some("v1/shop")).await;
    given_mapping(&emulator, case, domain, &two_zero, "$default", Some("shop")).await;
    given_mapping(&emulator, case, domain, &one_zero, "prod", None).await;

    let rows = [
        Row {
            case: "a two-segment key, on a named stage, in a 1.0 event",
            path: "/v1/shop/orders/9",
            version: "1.0",
            stage: "prod",
            reported: "/v1/shop/orders/9",
            proxy: "orders/9",
        },
        Row {
            case: "the key itself, with nothing under it",
            path: "/v1/shop",
            version: "1.0",
            stage: "prod",
            reported: "/v1/shop",
            proxy: "",
        },
        Row {
            case: "the domain's own root, under the mapping carrying no key",
            path: "/",
            version: "1.0",
            stage: "prod",
            reported: "/",
            proxy: "",
        },
        Row {
            case: "a trailing separator, which is a path of its own",
            path: "/v1/shop/orders/9/",
            version: "1.0",
            stage: "prod",
            reported: "/v1/shop/orders/9/",
            proxy: "orders/9/",
        },
        Row {
            // The target is decoded before anything of the api's is matched against it, so the
            // path the event reports is the decoded one — base path and remainder alike.
            case: "a percent-escaped segment under the key",
            path: "/v1/shop/caf%C3%A9/9",
            version: "1.0",
            stage: "prod",
            reported: "/v1/shop/café/9",
            proxy: "café/9",
        },
        Row {
            case: "a one-segment key, on the root stage, in a 2.0 event",
            path: "/shop/orders/9?colour=red",
            version: "2.0",
            stage: "$default",
            reported: "/shop/orders/9",
            proxy: "orders/9",
        },
        Row {
            case: "the mapping carrying no key at all, onto a named stage",
            path: "/items/9",
            version: "1.0",
            stage: "prod",
            reported: "/items/9",
            proxy: "items/9",
        },
    ];

    for row in rows {
        let query = row
            .path
            .split_once('?')
            .map(|(_path, query)| query)
            .unwrap_or_default();
        // The SAME request at each of the three front doors of one custom domain name: the
        // address the record published, the name as the `Host` of a request made at this
        // emulator's own endpoint, and the name carried in the reserved path namespace.
        let published = request_as(row.case, &authority, row.path, domain).await;
        let stated = send(&emulator, domain, "GET", row.path, &[("host", domain)]).await;
        let carried = send(
            &emulator,
            EMULATOR_ENDPOINT,
            "GET",
            &format!("/{NAMESPACE}/{domain}{}", row.path),
            &[("host", EMULATOR_ENDPOINT)],
        )
        .await;
        let answers: [(&str, u16, Value); 3] = [
            ("the published address", published.status, published.json()),
            ("the name as the Host", stated.status, stated.body.clone()),
            ("the name carried in the path", carried.status, carried.body),
        ];
        for (door, status, body) in answers {
            assert_eq!(
                status, SERVED,
                "case {:?} at {door}: expected {SERVED} from the mapped stage, got {status} \
                 {body}",
                row.case
            );
            assert_eq!(
                reported(&body, "version"),
                row.version,
                "case {:?} at {door}: expected a {} event, got {body}",
                row.case,
                row.version
            );
            assert_eq!(
                reported(&body, "stage"),
                row.stage,
                "case {:?} at {door}: expected the stage {:?} to serve it, got {body}",
                row.case,
                row.stage
            );
            // THE rule: both members that carry the request's path report the path the client
            // addressed the name at, base path and all.
            for member in ["path", "contextPath"] {
                assert_eq!(
                    reported(&body, member),
                    row.reported,
                    "case {:?} at {door}: expected the event's {member} to be {:?}, got {body}",
                    row.case,
                    row.reported
                );
            }
            // And the base path WAS consumed for the selection: the route matched the path left
            // under it, which is what the captured remainder reports.
            assert_eq!(
                reported(&body, "proxy"),
                row.proxy,
                "case {:?} at {door}: expected the route to capture {:?}, got {body}",
                row.case,
                row.proxy
            );
            assert_eq!(
                reported(&body, "query"),
                query,
                "case {:?} at {door}: expected the query string {query:?}, got {body}",
                row.case
            );
        }
    }
}

/// One row of the routing-rule table: the path the client asks for, the path the event must
/// report, and the remainder the route captured — which is where `stripBasePath` is observable.
struct RuleRow {
    case: &'static str,
    path: &'static str,
    reported: &'static str,
    proxy: &'static str,
}

#[tokio::test(flavor = "multi_thread")]
async fn a_routing_rules_matched_base_path_stays_in_the_path_the_event_reports() {
    let case = "two routing rules on one custom domain name";
    let (emulator, engine) = emulator_with_lambda();
    let function = given_function(&emulator, &engine, case, "rule-event-path", REPORT_PATH).await;
    let (api_id, _) = given_api(
        &emulator,
        case,
        lambda_integration(&function, "1.0"),
        PROXY_ROUTE,
        json!({ "stageName": "prod", "autoDeploy": true }),
    )
    .await;

    let domain = "rule-events.api.example.com";
    given_domain_name_in_mode(&emulator, case, domain, Some(ROUTING_RULE_ONLY)).await;
    // One rule that REMOVES the base path it matched from the path the api is given, and one
    // that leaves it — "the strip base path setting"
    // (`RoutingRuleActionInvokeApi$StripBasePath`).
    for (base_path, strip) in [("alpha", true), ("beta", false)] {
        let (status, created) = control(
            &emulator,
            "POST",
            &format!("/v2/domainnames/{domain}/routingrules"),
            Some(json!({
                "priority": 100,
                "conditions": [{ "matchBasePaths": { "anyOf": [base_path] } }],
                "actions": [{
                    "invokeApi": { "apiId": api_id, "stage": "prod", "stripBasePath": strip }
                }]
            })),
        )
        .await;
        assert_eq!(
            status, 201,
            "case {case:?}: CreateRoutingRule answered {status} {created}"
        );
    }

    let rows = [
        RuleRow {
            case: "a rule that strips the base path it matched",
            path: "/alpha/orders/9",
            reported: "/alpha/orders/9",
            proxy: "orders/9",
        },
        RuleRow {
            case: "a rule that leaves the base path it matched",
            path: "/beta/orders/9",
            reported: "/beta/orders/9",
            proxy: "beta/orders/9",
        },
    ];

    for row in rows {
        let answer = send(&emulator, domain, "GET", row.path, &[("host", domain)]).await;
        assert_eq!(
            answer.status, SERVED,
            "case {:?}: expected {SERVED} from the rule's stage, got {}",
            row.case,
            answer.summary()
        );
        for member in ["path", "contextPath"] {
            assert_eq!(
                reported(&answer.body, member),
                row.reported,
                "case {:?}: expected the event's {member} to be {:?}, got {}",
                row.case,
                row.reported,
                answer.summary()
            );
        }
        assert_eq!(
            reported(&answer.body, "proxy"),
            row.proxy,
            "case {:?}: expected the route to capture {:?}, got {}",
            row.case,
            row.proxy,
            answer.summary()
        );
    }
}

/// RULE: a host MORE THAN ONE record of the account stands for is served by the record NAMED
/// it, not by a wildcard record that also covers it — at the address that record published as
/// much as at this emulator's own endpoint, since the socket re-addresses the request under the
/// name of the record it stands for.
#[tokio::test(flavor = "multi_thread")]
async fn a_host_two_records_stand_for_is_served_by_the_record_named_it() {
    let case = "an exact record and an overlapping wildcard record";
    let (emulator, engine) = emulator_with_lambda();
    let function = given_function(&emulator, &engine, case, "overlap-event-path", REPORT_PATH)
        .await;
    // One api per record, each on a stage of its own, so an answer says which record's mapping
    // served the request.
    let (named_api, _) = given_api(
        &emulator,
        case,
        lambda_integration(&function, "1.0"),
        PROXY_ROUTE,
        json!({ "stageName": "named", "autoDeploy": true }),
    )
    .await;
    let (wildcard_api, _) = given_api(
        &emulator,
        case,
        lambda_integration(&function, "1.0"),
        PROXY_ROUTE,
        json!({ "stageName": "covered", "autoDeploy": true }),
    )
    .await;

    let named = "shop.stores.example.com";
    let wildcard = "*.stores.example.com";
    let named_authority = given_domain_name(&emulator, case, named).await;
    let wildcard_authority = given_domain_name(&emulator, case, wildcard).await;
    given_mapping(&emulator, case, named, &named_api, "named", None).await;
    given_mapping(&emulator, case, wildcard, &wildcard_api, "covered", None).await;

    // The host the exact record is NAMED, at both its own published address and this emulator's
    // endpoint: the record named it answers, and the wildcard record beside it does not.
    for (door, answered) in [
        (
            "the named record's published address",
            request_as(case, &named_authority, "/orders/9", named)
                .await
                .json(),
        ),
        (
            "the name as the Host",
            send(&emulator, named, "GET", "/orders/9", &[("host", named)])
                .await
                .body,
        ),
    ] {
        assert_eq!(
            reported(&answered, "stage"),
            "named",
            "case {case:?} at {door}: expected the record named the host to serve it, got \
             {answered}"
        );
        assert_eq!(
            reported(&answered, "path"),
            "/orders/9",
            "case {case:?} at {door}: expected the client's own path, got {answered}"
        );
    }

    // And a label only the WILDCARD record stands for reaches that record, at both of its doors
    // too — its own address carries the record's wildcard name, which names itself.
    for (door, answered) in [
        (
            "the wildcard record's published address",
            request_as(case, &wildcard_authority, "/orders/9", "eu.stores.example.com")
                .await
                .json(),
        ),
        (
            "a covered label as the Host",
            send(
                &emulator,
                "eu.stores.example.com",
                "GET",
                "/orders/9",
                &[("host", "eu.stores.example.com")],
            )
            .await
            .body,
        ),
    ] {
        assert_eq!(
            reported(&answered, "stage"),
            "covered",
            "case {case:?} at {door}: expected the wildcard record to serve a label nothing \
             else is named for, got {answered}"
        );
    }
}

/// RULE: which statement of the record answers a request cannot depend on the DOOR it arrived
/// at — so a routing rule conditioned on the request's `Host`
/// (`RoutingRuleCondition$MatchHeaders`, "matched if any of the header name and header value
/// globs are matched") holds for a request to the name at every one of them, including the two
/// where the name travels in the PATH because the client could not state it as the host.
#[tokio::test(flavor = "multi_thread")]
async fn a_rule_conditioned_on_the_host_holds_at_every_door_of_the_name() {
    let case = "a host-conditioned rule beside a base-path one";
    let (emulator, engine) = emulator_with_lambda();
    let function = given_function(&emulator, &engine, case, "host-rule-path", REPORT_PATH).await;
    // One api per rule, each on a stage of its own, so an answer says which rule served it.
    let (hosted_api, _) = given_api(
        &emulator,
        case,
        lambda_integration(&function, "1.0"),
        PROXY_ROUTE,
        json!({ "stageName": "hosted", "autoDeploy": true }),
    )
    .await;
    let (plain_api, _) = given_api(
        &emulator,
        case,
        lambda_integration(&function, "1.0"),
        PROXY_ROUTE,
        json!({ "stageName": "plain", "autoDeploy": true }),
    )
    .await;

    let domain = "host-rules.api.example.com";
    let authority = given_domain_name_in_mode(&emulator, case, domain, Some(ROUTING_RULE_ONLY))
        .await;
    // The host-conditioned rule carries the LOWER priority value, so it takes the request from
    // the base-path rule beside it wherever its condition holds — and the request falls to that
    // other rule wherever it does not, which is what tells the two apart.
    for (conditions, api_id, stage, priority) in [
        (
            json!([{ "matchHeaders": { "anyOf": [{ "header": "host", "valueGlob": domain }] } }]),
            &hosted_api,
            "hosted",
            50,
        ),
        (
            json!([{ "matchBasePaths": { "anyOf": ["orders"] } }]),
            &plain_api,
            "plain",
            100,
        ),
    ] {
        let (status, created) = control(
            &emulator,
            "POST",
            &format!("/v2/domainnames/{domain}/routingrules"),
            Some(json!({
                "priority": priority,
                "conditions": conditions,
                "actions": [{ "invokeApi": { "apiId": api_id, "stage": stage } }]
            })),
        )
        .await;
        assert_eq!(
            status, 201,
            "case {case:?}: CreateRoutingRule answered {status} {created}"
        );
    }

    for (door, answered) in [
        (
            "the published address",
            request_as(case, &authority, "/orders/9", domain).await.json(),
        ),
        (
            "the name as the Host",
            send(&emulator, domain, "GET", "/orders/9", &[("host", domain)])
                .await
                .body,
        ),
        (
            "the name carried in the path",
            send(
                &emulator,
                EMULATOR_ENDPOINT,
                "GET",
                &format!("/{NAMESPACE}/{domain}/orders/9"),
                &[("host", EMULATOR_ENDPOINT)],
            )
            .await
            .body,
        ),
    ] {
        assert_eq!(
            reported(&answered, "stage"),
            "hosted",
            "case {case:?} at {door}: expected the host-conditioned rule to serve it, got \
             {answered}"
        );
        assert_eq!(
            reported(&answered, "path"),
            "/orders/9",
            "case {case:?} at {door}: expected the client's own path, got {answered}"
        );
    }

    // And the condition is a condition: a request to a name the glob does not match falls to the
    // base-path rule instead, which is what says the field was read rather than assumed.
    let wildcard = "*.other.example.com";
    let other_authority = given_domain_name_in_mode(
        &emulator,
        case,
        wildcard,
        Some(ROUTING_RULE_ONLY),
    )
    .await;
    let (status, created) = control(
        &emulator,
        "POST",
        &format!("/v2/domainnames/{wildcard}/routingrules"),
        Some(json!({
            "priority": 50,
            "conditions": [
                { "matchHeaders": { "anyOf": [{ "header": "host", "valueGlob": domain }] } }
            ],
            "actions": [{ "invokeApi": { "apiId": hosted_api, "stage": "hosted" } }]
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: CreateRoutingRule answered {status} {created}"
    );
    let answered = request_as(case, &other_authority, "/orders/9", "eu.other.example.com").await;
    assert_eq!(
        answered.status,
        403,
        "case {case:?}: expected the gateway's refusal for a host the rule's glob does not \
         match, got {answered:?}"
    );
}
