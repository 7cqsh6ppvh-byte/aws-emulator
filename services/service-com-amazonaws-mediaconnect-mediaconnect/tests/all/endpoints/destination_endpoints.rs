// SPDX-License-Identifier: CC0-1.0

//! Destination endpoints, end to end over HTTP: the four operations that READ BACK, NARROW,
//! REPLACE and RETIRE the record `endpoints/endpoint_connections.rs` registers —
//! `GET /v1/destinationEndpoints`, `POST /v1/destinationEndpoints`,
//! `PUT /v1/destinationEndpoint/{Arn}` and `DELETE /v1/destinationEndpoint/{Arn}`.
//!
//! The rule the cases below pin is the one `endpoints/source_endpoints.rs` pins on the source
//! side, mirrored: a destination endpoint is a RESOURCE this service stores, so the batch
//! read, the listing, the update and the deregistration all answer from that one record —
//! member for member with the single read — and each of them is READABLE afterwards exactly as
//! it answered.
//!
//! The rows vary what that rule generalises over: which configuration variant (and so which
//! destination type and associated resource) the endpoint carries, which attribute a filter
//! selects on, how many endpoints the store holds beside the one under test, how small the
//! page is, which member an update names, and how many times a call is repeated.
//!
//! Nothing here waits on the wall clock — see `endpoints/source_endpoints.rs`.

use std::time::{Duration, SystemTime};

use serde_json::{json, Value};

use service_com_amazonaws_mediaconnect_mediaconnect::state as mc;

use crate::flow_lifecycle::{Emulator, REGION};
use crate::router_input_restart::{create_router_input, union, union_member};

/// Far enough behind that a change the store owes is certainly due.
const DUE_A_WHILE_AGO: Duration = Duration::from_secs(600);

/// An ARN satisfying the modelled `DestinationEndpointArn` pattern that no register minted,
/// so no store holds a destination endpoint for it.
const UNKNOWN_DESTINATION_ENDPOINT_ARN: &str =
    "arn:aws:mediaconnect:us-east-1:000000000000:destinationEndpoint:ffffffffffff";

/// An ARN satisfying the modelled `RouterInputArn` pattern that no create minted.
const UNKNOWN_ROUTER_INPUT_ARN: &str =
    "arn:aws:mediaconnect:us-east-1:000000000000:routerInput:ffffffffffff";

/// RegisterDestinationEndpoint (`POST /v1/destinationEndpoint`).
async fn register_destination_endpoint(
    emulator: &Emulator,
    body: Value,
) -> (u16, Option<String>, Value) {
    emulator
        .send("POST", "/v1/destinationEndpoint", Some(body))
        .await
}

/// GetDestinationEndpoint (`GET /v1/destinationEndpoint/{Arn}`).
async fn get_destination_endpoint(emulator: &Emulator, arn: &str) -> (u16, Option<String>, Value) {
    emulator
        .send("GET", &format!("/v1/destinationEndpoint/{arn}"), None)
        .await
}

/// UpdateDestinationEndpoint (`PUT /v1/destinationEndpoint/{Arn}`).
async fn update_destination_endpoint(
    emulator: &Emulator,
    arn: &str,
    body: Value,
) -> (u16, Option<String>, Value) {
    emulator
        .send("PUT", &format!("/v1/destinationEndpoint/{arn}"), Some(body))
        .await
}

/// DeregisterDestinationEndpoint (`DELETE /v1/destinationEndpoint/{Arn}`).
async fn deregister_destination_endpoint(
    emulator: &Emulator,
    arn: &str,
) -> (u16, Option<String>, Value) {
    emulator
        .send("DELETE", &format!("/v1/destinationEndpoint/{arn}"), None)
        .await
}

/// BatchGetDestinationEndpoint binds its `Arns` member to the `arns` query parameter, one
/// parameter per ARN (`GET /v1/destinationEndpoints`).
async fn batch_get_destination_endpoints(
    emulator: &Emulator,
    arns: &[&str],
) -> (u16, Option<String>, Value) {
    let query = arns
        .iter()
        .map(|arn| format!("arns={arn}"))
        .collect::<Vec<String>>()
        .join("&");
    let uri = if query.is_empty() {
        "/v1/destinationEndpoints".to_string()
    } else {
        format!("/v1/destinationEndpoints?{query}")
    };
    emulator.send("GET", &uri, None).await
}

/// ListDestinationEndpoints (`POST /v1/destinationEndpoints`), whose `MaxResults` and
/// `NextToken` are query parameters and whose `Filters` are the body.
async fn list_destination_endpoints(
    emulator: &Emulator,
    query: &str,
    body: Value,
) -> (u16, Option<String>, Value) {
    let uri = if query.is_empty() {
        "/v1/destinationEndpoints".to_string()
    } else {
        format!("/v1/destinationEndpoints?{query}")
    };
    emulator.send("POST", &uri, Some(body)).await
}

/// One STANDARD destination endpoint configuration over RTP, reachable from a public network.
fn standard_destination(name: &str, port: i64) -> Value {
    union(
        "Standard",
        "standard",
        json!({
            "name": name,
            "destinationNetworkingConfiguration": union(
                "Public",
                "public",
                json!({ "destinationAllowRules": [{ "cidr": "203.0.113.0/24" }] }),
            ),
            "protocolConfiguration": union(
                "Rtp",
                "rtp",
                json!({
                    "destinationAddress": "198.51.100.33",
                    "destinationIngestPort": port,
                    "forwardErrorCorrectionState": "DISABLED",
                }),
            ),
        }),
    )
}

/// Register one STANDARD destination endpoint over the wire and answer `(ARN, registered
/// endpoint)`.
async fn minted_destination_endpoint(
    emulator: &Emulator,
    name: &str,
    body: Value,
) -> (String, Value) {
    let (status, code, registered) = register_destination_endpoint(emulator, body).await;
    assert_eq!(
        (status, code.as_deref()),
        (201, None),
        "RegisterDestinationEndpoint expected 201 for {name:?}, got {status} {code:?}: \
         {registered}"
    );
    let arn = registered["destinationEndpoint"]["arn"]
        .as_str()
        .unwrap_or_else(|| panic!("the registered endpoint carries its ARN: {registered}"))
        .to_string();
    (arn, registered)
}

/// Mint one router input over the wire whose configuration says the CALLER keeps the
/// destination endpoint, and answer `(ARN, name)` — the resource a ROUTER INPUT destination
/// endpoint projects.
async fn minted_router_input(emulator: &Emulator, name: &str) -> (String, String) {
    let (status, code, created) = create_router_input(
        emulator,
        json!({
            "name": name,
            "configuration": union(
                "DestinationEndpoint",
                "destinationEndpoint",
                json!({
                    "endpointLifecycleManagement": mc::ENDPOINT_LIFECYCLE_UNMANAGED,
                    "sourceTransitDecryption": union("Automatic", "automatic", json!({})),
                }),
            ),
            "maximumBitrate": 20_000_000i64,
            "routingScope": "REGIONAL",
            "tier": "INPUT_20",
        }),
    )
    .await;
    assert_eq!(
        (status, code.as_deref()),
        (201, None),
        "CreateRouterInput expected 201 for {name:?}, got {status} {code:?}: {created}"
    );
    let arn = created["routerInput"]["arn"]
        .as_str()
        .unwrap_or_else(|| panic!("the minted router input carries its ARN: {created}"))
        .to_string();
    (arn, name.to_string())
}

/// Make the removal a deregistration owes `arn` due, without waiting for it.
fn make_removal_due(emulator: &Emulator, arn: &str) {
    let state = emulator
        .engine
        .state::<mc::ComAmazonawsMediaconnectMediaconnectState>();
    let mut store = state.lock();
    let endpoint = store
        .destination_endpoints
        .get_mut(arn)
        .expect("the store holds the destination endpoint under test");
    endpoint.removal_due_at = Some(SystemTime::now() - DUE_A_WHILE_AGO);
}

#[tokio::test]
async fn batch_get_destination_endpoint_answers_the_same_records_the_single_read_does() {
    let emulator = Emulator::new();
    let (router_input_arn, router_input_name) = minted_router_input(&emulator, "batched-input").await;

    // One row per configuration variant, so the batch read is asserted over both kinds of
    // destination endpoint rather than over one.
    let rows: Vec<(&str, Value, &str, String)> = vec![
        (
            "standard",
            json!({ "configuration": standard_destination("batched-standard", 5004) }),
            "STANDARD",
            "batched-standard".to_string(),
        ),
        (
            "router input",
            json!({
                "configuration": union(
                    "RouterInput",
                    "routerInput",
                    json!({ "routerInputArn": router_input_arn }),
                ),
            }),
            "ROUTER_INPUT",
            router_input_name,
        ),
    ];

    let mut arns: Vec<String> = Vec::new();
    for (case, body, destination_type, name) in rows {
        let (arn, registered) = minted_destination_endpoint(&emulator, case, body).await;
        assert_eq!(
            (
                registered["destinationEndpoint"]["destinationType"].as_str(),
                registered["destinationEndpoint"]["name"].as_str(),
            ),
            (Some(destination_type), Some(name.as_str())),
            "case {case:?}: the type and the name follow from the configuration: {registered}"
        );

        // The batch read and the single read answer the SAME record.
        let (batch_status, batch_code, batch) = batch_get_destination_endpoints(&emulator, &[&arn]).await;
        assert_eq!(
            (batch_status, batch_code.as_deref()),
            (200, None),
            "case {case:?}: BatchGetDestinationEndpoint answers 200, got {batch_status} \
             {batch_code:?}: {batch}"
        );
        let (_, _, read) = get_destination_endpoint(&emulator, &arn).await;
        assert_eq!(
            batch["destinationEndpoints"][0], read["destinationEndpoint"],
            "case {case:?}: the batch read agrees with the single read: {batch}"
        );
        assert_eq!(
            batch["errors"].as_array().map(Vec::len),
            Some(0),
            "case {case:?}: an ARN that resolved needs no Errors entry: {batch}"
        );
        arns.push(arn);
    }

    // Several ARNs at once, one of which resolves nothing: the whole request is answered, the
    // endpoints that resolved are reported once each, and the one that did not is an `Errors`
    // entry carrying the code that ARN would have earned on its own.
    let requested: Vec<&str> = vec![
        arns[0].as_str(),
        arns[1].as_str(),
        arns[0].as_str(),
        UNKNOWN_DESTINATION_ENDPOINT_ARN,
    ];
    let (_, _, batch) = batch_get_destination_endpoints(&emulator, &requested).await;
    assert_eq!(
        batch["destinationEndpoints"].as_array().map(Vec::len),
        Some(2),
        "a repeated ARN is reported once: {batch}"
    );
    assert_eq!(
        (
            batch["errors"].as_array().map(Vec::len),
            batch["errors"][0]["arn"].as_str(),
            batch["errors"][0]["code"].as_str(),
        ),
        (
            Some(1),
            Some(UNKNOWN_DESTINATION_ENDPOINT_ARN),
            Some("NotFoundException")
        ),
        "an ARN that resolves nothing is an Errors entry, not a failure of the call: {batch}"
    );
    assert_eq!(
        batch["errors"][0]["message"].as_str(),
        Some(mc::not_found_message(UNKNOWN_DESTINATION_ENDPOINT_ARN).as_str()),
        "and it is worded in the service's one not-found envelope: {batch}"
    );
}

#[tokio::test]
async fn list_destination_endpoints_pages_and_filters_every_stored_endpoint() {
    let emulator = Emulator::new();
    let (router_input_arn, _) = minted_router_input(&emulator, "listed-input").await;

    // Endpoints that differ along what the three `DestinationEndpointFilter` members select
    // on: the Region they are in, the type they are, and the name they carry.
    let mut registered: Vec<String> = Vec::new();
    for (name, region) in [("alpha-dest", "us-east-1"), ("beta-dest", "eu-west-1")] {
        let (arn, _) = minted_destination_endpoint(
            &emulator,
            name,
            json!({
                "configuration": standard_destination(name, 5004),
                "regionName": region,
            }),
        )
        .await;
        registered.push(arn);
    }
    let (projected_arn, _) = minted_destination_endpoint(
        &emulator,
        "projected-dest",
        json!({
            "configuration": union(
                "RouterInput",
                "routerInput",
                json!({ "routerInputArn": router_input_arn }),
            ),
        }),
    )
    .await;
    registered.push(projected_arn);

    // Every stored endpoint is listed, exactly once, however small the page.
    let mut seen: Vec<String> = Vec::new();
    let mut next_token: Option<String> = None;
    loop {
        let query = match next_token.as_deref() {
            Some(token) => format!("maxResults=1&nextToken={token}"),
            None => "maxResults=1".to_string(),
        };
        let (status, code, page) = list_destination_endpoints(&emulator, &query, json!({})).await;
        assert_eq!(
            (status, code.as_deref()),
            (200, None),
            "ListDestinationEndpoints answers 200, got {status} {code:?}: {page}"
        );
        assert!(
            page["destinationEndpoints"]
                .as_array()
                .is_some_and(|entries| entries.len() <= 1),
            "a page holds at most the maxResults asked for: {page}"
        );
        for entry in page["destinationEndpoints"].as_array().unwrap_or(&Vec::new()) {
            seen.push(entry["arn"].as_str().unwrap_or_default().to_string());
        }
        next_token = page["nextToken"].as_str().map(ToString::to_string);
        if next_token.is_none() {
            break;
        }
    }
    seen.sort();
    let mut expected = registered.clone();
    expected.sort();
    assert_eq!(
        seen, expected,
        "paging reports every stored endpoint exactly once"
    );

    // The summary is a projection of the same record the full read answers.
    let (_, _, listed) = list_destination_endpoints(&emulator, "", json!({})).await;
    let summary = listed["destinationEndpoints"]
        .as_array()
        .and_then(|entries| {
            entries
                .iter()
                .find(|entry| entry["arn"].as_str() == Some(registered[0].as_str()))
        })
        .cloned()
        .unwrap_or(Value::Null);
    let (_, _, read) = get_destination_endpoint(&emulator, &registered[0]).await;
    for member in [
        "arn",
        "id",
        "name",
        "destinationType",
        "regionName",
        "lifecycleManagement",
        "registrationState",
        "connectionState",
        "createdAt",
    ] {
        assert_eq!(
            summary[member], read["destinationEndpoint"][member],
            "member {member:?}: the summary reports what the full read reports: {summary}"
        );
    }
    assert_eq!(
        summary["messageCount"].as_i64(),
        Some(0),
        "the summary counts the messages the full read lists: {summary}"
    );

    // And each filter selects on its own attribute.
    let rows: Vec<(&str, Value, usize)> = vec![
        (
            "regionNames",
            union("RegionNames", "regionNames", json!(["eu-west-1"])),
            1,
        ),
        (
            "destinationTypes",
            union(
                "DestinationTypes",
                "destinationTypes",
                json!(["ROUTER_INPUT"]),
            ),
            1,
        ),
        (
            "destinationTypes naming both",
            union(
                "DestinationTypes",
                "destinationTypes",
                json!(["ROUTER_INPUT", "STANDARD"]),
            ),
            3,
        ),
        (
            "nameContains",
            union("NameContains", "nameContains", json!(["alpha"])),
            1,
        ),
        (
            "a filter nothing satisfies",
            union("NameContains", "nameContains", json!(["no-such-name"])),
            0,
        ),
    ];
    for (case, filter, expected_count) in rows {
        let (status, _, filtered) =
            list_destination_endpoints(&emulator, "", json!({ "filters": [filter] })).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the filtered listing answers 200: {filtered}"
        );
        assert_eq!(
            filtered["destinationEndpoints"].as_array().map(Vec::len),
            Some(expected_count),
            "case {case:?}: the filter selects on its own attribute, got {filtered}"
        );
    }

    // Two filters narrow by BOTH, because each element states one criterion the endpoint must
    // satisfy.
    let (_, _, both) = list_destination_endpoints(
        &emulator,
        "",
        json!({
            "filters": [
                union("DestinationTypes", "destinationTypes", json!(["STANDARD"])),
                union("RegionNames", "regionNames", json!(["eu-west-1"])),
            ],
        }),
    )
    .await;
    assert_eq!(
        both["destinationEndpoints"].as_array().map(Vec::len),
        Some(1),
        "a request carrying several filters is narrowed by all of them: {both}"
    );

    // A pagination token this service never issued is a semantic error, not a key to page
    // from.
    let (token_status, token_code, token) =
        list_destination_endpoints(&emulator, "nextToken=not-an-arn", json!({})).await;
    assert_eq!(
        (token_status, token_code.as_deref()),
        (400, Some("BadRequestException")),
        "an invented NextToken is refused, got {token_status} {token_code:?}: {token}"
    );
}

#[tokio::test]
async fn update_destination_endpoint_replaces_only_what_it_names() {
    let emulator = Emulator::new();
    let (arn, registered) = minted_destination_endpoint(
        &emulator,
        "updated-dest",
        json!({
            "configuration": standard_destination("updated-dest", 5004),
            "description": "before",
        }),
    )
    .await;

    // A request that names only the description leaves the configuration alone.
    let (status, code, updated) =
        update_destination_endpoint(&emulator, &arn, json!({ "description": "after" })).await;
    assert_eq!(
        (status, code.as_deref()),
        (202, None),
        "UpdateDestinationEndpoint accepts the change with 202, got {status} {code:?}: \
         {updated}"
    );
    assert_eq!(
        updated["destinationEndpoint"]["description"].as_str(),
        Some("after"),
        "the description the request named is stored: {updated}"
    );
    assert_eq!(
        updated["destinationEndpoint"]["configuration"],
        registered["destinationEndpoint"]["configuration"],
        "a member the request omits leaves the stored value alone: {updated}"
    );

    // A replacement configuration is stored, and the name and the ingest port the endpoint
    // reports are re-derived from it.
    let (_, _, reconfigured) = update_destination_endpoint(
        &emulator,
        &arn,
        json!({ "configuration": standard_destination("renamed-dest", 5009) }),
    )
    .await;
    assert_eq!(
        reconfigured["destinationEndpoint"]["name"].as_str(),
        Some("renamed-dest"),
        "the name is re-derived from the replacement configuration: {reconfigured}"
    );
    assert_eq!(
        union_member(
            union_member(
                &reconfigured["destinationEndpoint"]["configuration"],
                "Standard",
                "standard",
            )
            .get("protocolConfiguration")
            .unwrap_or(&Value::Null),
            "Rtp",
            "rtp",
        )["destinationIngestPort"]
            .as_i64(),
        Some(5009),
        "and so is the port it receives on: {reconfigured}"
    );
    assert_eq!(
        reconfigured["destinationEndpoint"]["description"].as_str(),
        Some("after"),
        "the description survives a configuration-only update: {reconfigured}"
    );

    // The update is READABLE: the response was the stored record.
    let (_, _, read) = get_destination_endpoint(&emulator, &arn).await;
    assert_eq!(
        read["destinationEndpoint"], reconfigured["destinationEndpoint"],
        "the read answers the record the update left behind: {read}"
    );

    // A replacement configuration naming a router input the account does not hold would make
    // the endpoint project nothing, so it is refused — and nothing is stored for it.
    let (refused_status, refused_code, refused) = update_destination_endpoint(
        &emulator,
        &arn,
        json!({
            "configuration": union(
                "RouterInput",
                "routerInput",
                json!({ "routerInputArn": UNKNOWN_ROUTER_INPUT_ARN }),
            ),
        }),
    )
    .await;
    assert_eq!(
        (refused_status, refused_code.as_deref()),
        (400, Some("BadRequestException")),
        "an unresolvable router input is refused, got {refused_status} {refused_code:?}: \
         {refused}"
    );
    let (_, _, unchanged) = get_destination_endpoint(&emulator, &arn).await;
    assert_eq!(
        unchanged["destinationEndpoint"], reconfigured["destinationEndpoint"],
        "a refused update changes nothing at all: {unchanged}"
    );

    // An ARN the store holds no endpoint for addresses nothing.
    let (missing_status, missing_code, missing) = update_destination_endpoint(
        &emulator,
        UNKNOWN_DESTINATION_ENDPOINT_ARN,
        json!({ "description": "nowhere" }),
    )
    .await;
    assert_eq!(
        (missing_status, missing_code.as_deref()),
        (404, Some("NotFoundException")),
        "an unresolvable ARN is refused 404, got {missing_status} {missing_code:?}: {missing}"
    );
}

#[tokio::test]
async fn deregister_destination_endpoint_takes_the_endpoint_away() {
    let emulator = Emulator::new();
    let (arn, registered) = minted_destination_endpoint(
        &emulator,
        "deregistered-dest",
        json!({ "configuration": standard_destination("deregistered-dest", 5004) }),
    )
    .await;
    let name = registered["destinationEndpoint"]["name"]
        .as_str()
        .unwrap_or_default()
        .to_string();

    let (status, code, deregistered) = deregister_destination_endpoint(&emulator, &arn).await;
    assert_eq!(
        (status, code.as_deref()),
        (200, None),
        "DeregisterDestinationEndpoint answers 200, got {status} {code:?}: {deregistered}"
    );
    assert_eq!(
        (
            deregistered["arn"].as_str(),
            deregistered["name"].as_str()
        ),
        (Some(arn.as_str()), Some(name.as_str())),
        "the response names the endpoint the call acted on: {deregistered}"
    );

    // Until the clock completes it the endpoint is readable, in the state the accepted call
    // reported — and an endpoint on its way out is not one a later call can reconfigure.
    let (read_status, _, read) = get_destination_endpoint(&emulator, &arn).await;
    assert_eq!(
        read_status, 200,
        "the endpoint is still readable while its deregistration is in flight: {read}"
    );
    assert_eq!(
        read["destinationEndpoint"]["registrationState"].as_str(),
        Some(mc::ENDPOINT_REGISTRATION_STATE_DEREGISTERING),
        "the endpoint reports DEREGISTERING: {read}"
    );
    let (conflict_status, conflict_code, conflict) =
        update_destination_endpoint(&emulator, &arn, json!({ "description": "too late" })).await;
    assert_eq!(
        (conflict_status, conflict_code.as_deref()),
        (409, Some("ConflictException")),
        "an update of a deregistering endpoint is refused, got {conflict_status} \
         {conflict_code:?}: {conflict}"
    );

    // `@idempotent`: the repeat answers the same thing rather than restarting anything.
    let (repeat_status, _, repeat) = deregister_destination_endpoint(&emulator, &arn).await;
    assert_eq!(
        (repeat_status, repeat["arn"].as_str()),
        (200, Some(arn.as_str())),
        "the repeated deregistration answers the same endpoint: {repeat}"
    );

    // Once the clock completes it the record is GONE: there is no terminal deregistered state
    // for it to be reported in, so every read side says so.
    make_removal_due(&emulator, &arn);
    let (gone_status, gone_code, gone) = get_destination_endpoint(&emulator, &arn).await;
    assert_eq!(
        (gone_status, gone_code.as_deref()),
        (404, Some("NotFoundException")),
        "the deregistered endpoint is gone, got {gone_status} {gone_code:?}: {gone}"
    );
    let (_, _, batch) = batch_get_destination_endpoints(&emulator, &[&arn]).await;
    assert_eq!(
        (
            batch["destinationEndpoints"].as_array().map(Vec::len),
            batch["errors"][0]["arn"].as_str(),
        ),
        (Some(0), Some(arn.as_str())),
        "the batch read reports it as an Errors entry: {batch}"
    );
    let (_, _, listed) = list_destination_endpoints(&emulator, "", json!({})).await;
    assert_eq!(
        listed["destinationEndpoints"].as_array().map(Vec::len),
        Some(0),
        "and it is listed nowhere: {listed}"
    );
    let (missing_status, missing_code, missing) =
        deregister_destination_endpoint(&emulator, &arn).await;
    assert_eq!(
        (missing_status, missing_code.as_deref()),
        (404, Some("NotFoundException")),
        "and deregistering it again addresses nothing, got {missing_status} \
         {missing_code:?}: {missing}"
    );
}

#[tokio::test]
async fn a_destination_endpoint_is_registered_in_the_region_the_request_names() {
    let emulator = Emulator::new();

    // `RegionName` is "the name of the Amazon Web Services Region in which to register the
    // destination endpoint. Defaults to the current region if not specified" — the current
    // Region being the one the request was signed for.
    for (case, body, expected_region) in [
        (
            "no RegionName",
            json!({ "configuration": standard_destination("default-region", 5004) }),
            REGION,
        ),
        (
            "a RegionName",
            json!({
                "configuration": standard_destination("named-region", 5004),
                "regionName": "ap-southeast-2",
            }),
            "ap-southeast-2",
        ),
    ] {
        let (arn, registered) = minted_destination_endpoint(&emulator, case, body).await;
        assert_eq!(
            registered["destinationEndpoint"]["regionName"].as_str(),
            Some(expected_region),
            "case {case:?}: the endpoint is located in that Region: {registered}"
        );
        // The ARN carries the Region the call was signed for, whatever Region the endpoint is
        // located in.
        assert!(
            arn.contains(&format!(":mediaconnect:{REGION}:")),
            "case {case:?}: the minted ARN carries the signing Region, got {arn:?}"
        );
        let (_, _, listed) = list_destination_endpoints(
            &emulator,
            "",
            json!({
                "filters": [union("RegionNames", "regionNames", json!([expected_region]))],
            }),
        )
        .await;
        assert!(
            listed["destinationEndpoints"]
                .as_array()
                .is_some_and(|entries| entries
                    .iter()
                    .any(|entry| entry["arn"].as_str() == Some(arn.as_str()))),
            "case {case:?}: and the Region filter finds it: {listed}"
        );
    }

    // A RegionName that is no Region name at all is refused.
    let (status, code, refused) = register_destination_endpoint(
        &emulator,
        json!({
            "configuration": standard_destination("bad-region", 5004),
            "regionName": "Not A Region",
        }),
    )
    .await;
    assert_eq!(
        (status, code.as_deref()),
        (400, Some("BadRequestException")),
        "a RegionName outside the form every ARN segment takes is refused, got {status} \
         {code:?}: {refused}"
    );
}
