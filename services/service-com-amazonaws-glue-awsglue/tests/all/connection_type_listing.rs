// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for `ListConnectionTypes`: the discovery listing of the connection types
//! a connection can be created with.
//!
//! The rule under test: the listing reports ONE brief per connection type the service serves
//! — every connector the service itself ships and every custom type this account registered
//! ("including both built-in connection types and custom connection types registered via
//! `RegisterConnectionType`") — each carrying the identity, the description and the
//! capabilities a `DescribeConnectionType` of that same type reports, one `MaxResults`-sized
//! page at a time in a stable order whose pages concatenate to the whole set exactly once,
//! with an opaque `NextToken` that is honoured only where this store minted it for this
//! listing.
//!
//! The rows of each suite differ along what the rule generalises over: the page size asked
//! for (each published bound, sizes between them and none at all), the kind of type reported
//! (a relational engine, a SaaS source read over REST, an Amazon Web Services service, a VPC
//! path, a record stream, a custom registered connector), how many custom types this account
//! holds (none, one, several), whether a registration carried a description, and how a value
//! that was not minted for this listing is shaped.
//!
//! The members a brief carries are those of the modelled `ConnectionTypeBrief`
//! (`smithy_query(query="shape",shape="ConnectionTypeBrief")`), and the page size bounds are
//! the range of `ListConnectionTypesRequest$MaxResults`
//! (`smithy_query(query="operation",operation="ListConnectionTypes")`).
//!
//! Every call goes over the wire through the shared [`crate::wire`] harness, so what is
//! asserted is HTTP behaviour and not a direct call into a handler.

use std::collections::BTreeSet;

use serde_json::{json, Value};
use service_com_amazonaws_glue_awsglue::ops::types::CONNECTION_TYPE_VALUES;
use service_com_amazonaws_glue_awsglue::state::{encode_page_token, listing_scope, PageTokens};
use smithy_server_runtime::MultiServiceRouter;

use crate::wire::{call, emulator, error_code, error_message, ok};

/// The smallest page the listing serves: the minimum of `MaxResults`'s modelled range.
const MIN_PAGE_SIZE: i64 = 1;

/// The largest page it serves: the maximum of that range.
const MAX_PAGE_SIZE: i64 = 100;

/// The refusal a continuation token this listing did not mint earns, worded as the sibling
/// Glue listings word it.
const TOKEN_REFUSAL: &str = "Invalid pagination token.";

/// One page of the listing, which must be answered.
async fn list(router: &MultiServiceRouter, request: &Value) -> Value {
    ok(router, "ListConnectionTypes", request).await
}

/// Read one connection type's own description, which must be answered.
async fn describe(router: &MultiServiceRouter, connection_type: &str) -> Value {
    ok(
        router,
        "DescribeConnectionType",
        &json!({ "ConnectionType": connection_type }),
    )
    .await
}

/// The capability member the catalog publishes for no connector the service ships: whether a
/// connector retrieves the resources of its source is what a REGISTRATION's own REST
/// configuration states, so neither read of a shipped connector reports it.
const REGISTERED_ONLY_CAPABILITY: &str = "SupportsResourceRetrieval";

/// The capabilities a BRIEF of `read`'s type must report: the document a read of it reports,
/// less the one flag only a read of a REGISTERED connector carries — the catalog publishes one
/// capability document per type, so a brief and a read of the same type cannot disagree about
/// any member either of them carries.
fn brief_capabilities(read: &Value, registered: bool) -> Value {
    let mut capabilities = read
        .get("Capabilities")
        .cloned()
        .unwrap_or_else(|| panic!("a read must report capabilities, got {read}"));
    let removed = capabilities
        .as_object_mut()
        .and_then(|members| members.remove(REGISTERED_ONLY_CAPABILITY));
    assert_eq!(
        removed.is_some(),
        registered,
        "{REGISTERED_ONLY_CAPABILITY} is reported for a registered connector and for no \
         other, got {read}"
    );
    capabilities
}

/// The briefs a page reports, in the order the service returned them.
fn briefs_in(page: &Value) -> Vec<Value> {
    page.get("ConnectionTypes")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("every answer must report a ConnectionTypes list, got {page}"))
        .clone()
}

/// The types a page reports, in the order the service returned them.
fn types_in(page: &Value) -> Vec<String> {
    briefs_in(page)
        .iter()
        .map(|brief| {
            brief
                .get("ConnectionType")
                .and_then(Value::as_str)
                .unwrap_or_else(|| panic!("every brief names the type it is about, got {brief}"))
                .to_string()
        })
        .collect()
}

/// The request one page of a walk is asked for with: the page size, where the walk names
/// one, and the token the previous page handed back.
fn page_request(page_size: Option<i64>, token: Option<&str>) -> Value {
    let mut request = json!({});
    if let Some(page_size) = page_size {
        request["MaxResults"] = json!(page_size);
    }
    if let Some(token) = token {
        request["NextToken"] = json!(token);
    }
    request
}

/// Walk the whole listing `page_size` types at a time — `None` naming no `MaxResults` at all
/// — and return every type reported, in the order the pages reported them.
async fn walk(router: &MultiServiceRouter, page_size: Option<i64>) -> Vec<String> {
    let case = format!("MaxResults {page_size:?}");
    let mut reported: Vec<String> = Vec::new();
    let mut token: Option<String> = None;
    // A page carries at least one type, so a terminating walk takes no more calls than the
    // listing holds types; the bound is several times that, generous room before a walk that
    // hands out tokens for ever is reported as the failure it is.
    let calls_allowed = 4 * CONNECTION_TYPE_VALUES.len() + 16;
    for _ in 0..calls_allowed {
        let page = list(router, &page_request(page_size, token.as_deref())).await;
        let types = types_in(&page);
        if let Some(page_size) = page_size {
            assert!(
                i64::try_from(types.len()).unwrap_or(i64::MAX) <= page_size,
                "case {case}: a page holds at most that many types, got {} ({types:?})",
                types.len()
            );
        }
        reported.extend(types);
        token = page
            .get("NextToken")
            .and_then(Value::as_str)
            .map(str::to_string);
        if token.is_none() {
            return reported;
        }
    }
    panic!(
        "case {case}: the walk must terminate within {calls_allowed} call(s), got {} type(s)",
        reported.len()
    )
}

/// One connector property declaration: the smallest `ConnectorProperty` the model admits is
/// a `Name`, a `Required` flag and a `PropertyType` (all three required).
fn connector_property(name: &str, required: bool, property_type: &str) -> Value {
    json!({ "Name": name, "Required": required, "PropertyType": property_type })
}

/// Register one custom, REST-based connection type accepting `authentication_types`, with
/// the `Description` the caller names, if any.
async fn register(
    router: &MultiServiceRouter,
    connection_type: &str,
    authentication_types: &[&str],
    description: Option<&str>,
) {
    let mut authentication = json!({ "AuthenticationTypes": authentication_types });
    if authentication_types.contains(&"BASIC") {
        authentication["BasicAuthenticationProperties"] = json!({
            "Username": connector_property("Username", true, "USER_INPUT"),
            "Password": connector_property("Password", true, "SECRET"),
        });
    }
    if authentication_types.contains(&"OAUTH2") {
        authentication["OAuth2Properties"] = json!({
            "OAuth2GrantType": "CLIENT_CREDENTIALS",
            "ClientCredentialsProperties": {
                "TokenUrl": connector_property("TokenUrl", true, "USER_INPUT"),
                "ClientId": connector_property("ClientId", true, "USER_INPUT"),
                "ClientSecret": connector_property("ClientSecret", true, "SECRET"),
            },
        });
    }
    if authentication_types.contains(&"CUSTOM") {
        authentication["CustomAuthenticationProperties"] = json!({
            "AuthenticationParameters": [connector_property("apiKey", true, "SECRET")],
        });
    }

    let mut request = json!({
        "ConnectionType": connection_type,
        "IntegrationType": "REST",
        "ConnectionProperties": {
            "Url": connector_property("InstanceUrl", true, "USER_INPUT"),
        },
        "ConnectorAuthenticationConfiguration": authentication,
        "RestConfiguration": {
            "ValidationEndpointConfiguration": {
                "RequestMethod": "GET",
                "RequestPath": "/v1/ping",
                "ResponseConfiguration": { "ResultPath": "$.status" },
            },
        },
    });
    if let Some(description) = description {
        request["Description"] = json!(description);
    }
    ok(router, "RegisterConnectionType", &request).await;
}

/// The brief the whole listing reports for `connection_type`, which must be there exactly
/// once.
async fn brief_of(router: &MultiServiceRouter, connection_type: &str) -> Value {
    let mut found: Vec<Value> = Vec::new();
    let mut token: Option<String> = None;
    loop {
        let page = list(router, &page_request(Some(MAX_PAGE_SIZE), token.as_deref())).await;
        found.extend(briefs_in(&page).into_iter().filter(|brief| {
            brief.get("ConnectionType").and_then(Value::as_str) == Some(connection_type)
        }));
        token = page
            .get("NextToken")
            .and_then(Value::as_str)
            .map(str::to_string);
        if token.is_none() {
            break;
        }
    }
    assert_eq!(
        found.len(),
        1,
        "case {connection_type}: the listing must report this type exactly once, got {found:?}"
    );
    found.remove(0)
}

/// EVERY connection type a connection can be created with is listed, each exactly once, and
/// the listing reports no type the service does not serve. The order is the service's own and
/// is stable: two walks of the same store report the same sequence.
#[tokio::test]
async fn every_connection_type_the_service_serves_is_listed_exactly_once() {
    let router = emulator();

    let reported = walk(&router, None).await;
    let distinct: BTreeSet<&String> = reported.iter().collect();
    assert_eq!(
        distinct.len(),
        reported.len(),
        "the listing must report each type once, got {reported:?}"
    );
    assert_eq!(
        distinct
            .iter()
            .map(|name| name.as_str())
            .collect::<BTreeSet<&str>>(),
        CONNECTION_TYPE_VALUES.iter().copied().collect::<BTreeSet<&str>>(),
        "the listing must report exactly the types a connection can be created with, got \
         {reported:?}"
    );
    assert_eq!(
        walk(&router, None).await,
        reported,
        "the order the listing reports its types in must be stable across calls"
    );
}

/// Each brief carries what a read of THAT type reports: the type's own description and the
/// authentication types, data operations and compute environments its capabilities name.
///
/// The rows are the kinds of entry the service serves — a relational engine, three SaaS
/// sources whose vendors take different credentials, an Amazon Web Services service, a record
/// stream, a VPC path that takes no credentials and a view validation — none of them the type
/// the issue cited.
#[tokio::test]
async fn each_brief_reports_what_a_read_of_that_type_reports() {
    let router = emulator();

    for connection_type in [
        "ORACLE",
        "SLACK",
        "SERVICENOW",
        "DATADOG",
        "TIMESTREAM",
        "KAFKA",
        "NETWORK",
        "VIEW_VALIDATION_ATHENA",
    ] {
        let case = connection_type;
        let brief = brief_of(&router, connection_type).await;
        let read = describe(&router, connection_type).await;

        assert_eq!(
            brief.get("Description"),
            read.get("Description"),
            "case {case}: the brief must describe the type as a read of it does, got {brief} \
             and {read}"
        );
        assert_eq!(
            brief.get("Capabilities"),
            Some(&brief_capabilities(&read, false)),
            "case {case}: the brief must report the capabilities a read of it reports, got \
             {brief} and {read}"
        );
        // The capabilities are the modelled required members of `Capabilities`, so each one
        // is reported even where the type supports none of that kind (a VPC path runs no
        // data operation).
        for member in [
            "SupportedAuthenticationTypes",
            "SupportedDataOperations",
            "SupportedComputeEnvironments",
        ] {
            assert!(
                brief["Capabilities"].get(member).and_then(Value::as_array).is_some(),
                "case {case}: the brief's capabilities must report {member}, got {brief}"
            );
        }
    }
}

/// The listing pages by `MaxResults`: a page holds at most that many types, the pages
/// concatenate to exactly the listing a single page reports, and a `NextToken` is handed out
/// only while types remain.
///
/// The rows are each published bound of the member's range, two sizes between them, and no
/// `MaxResults` at all.
#[tokio::test]
async fn the_listing_pages_by_max_results() {
    let router = emulator();

    let whole = walk(&router, None).await;
    for page_size in [MIN_PAGE_SIZE, 2, 7, 37, MAX_PAGE_SIZE] {
        assert_eq!(
            walk(&router, Some(page_size)).await,
            whole,
            "case MaxResults {page_size}: the pages must concatenate to the whole listing"
        );
    }

    // One page past each bound of the member's own range, which the request boundary refuses
    // rather than serving a page of no types or of more than the listing admits.
    for page_size in [MIN_PAGE_SIZE - 1, MAX_PAGE_SIZE + 1] {
        let (status, body) = call(
            &router,
            "ListConnectionTypes",
            &json!({ "MaxResults": page_size }),
        )
        .await;
        assert_eq!(
            status, 400,
            "case MaxResults {page_size}: a page size outside the modelled range must be \
             refused, got {status} with {body}"
        );
    }
}

/// A custom type this account registered is listed BESIDE the connectors the service ships,
/// carrying the description its registration stated and the authentication types its
/// connector declared; deleting it takes it out of the listing and leaves every other type
/// where it was.
///
/// The rows differ in the credentials the registered connector accepts, how many of them it
/// accepts, and whether the registration carried a description.
#[tokio::test]
async fn a_registered_connection_type_is_listed_beside_the_connectors_the_service_ships() {
    let router = emulator();

    let shipped = walk(&router, None).await;

    struct Row {
        connection_type: &'static str,
        authentication_types: &'static [&'static str],
        description: Option<&'static str>,
    }
    let rows: &[Row] = &[
        Row {
            connection_type: "REST-orders",
            authentication_types: &["OAUTH2"],
            description: Some("the orders service of the warehouse"),
        },
        Row {
            connection_type: "REST-invoices",
            authentication_types: &["BASIC", "CUSTOM"],
            description: None,
        },
        Row {
            connection_type: "REST-shipments",
            authentication_types: &["BASIC"],
            description: Some("the carrier's shipment tracking API"),
        },
    ];

    for row in rows {
        register(
            &router,
            row.connection_type,
            row.authentication_types,
            row.description,
        )
        .await;
    }

    let listed = walk(&router, None).await;
    assert_eq!(
        listed.len(),
        shipped.len() + rows.len(),
        "every registered type must be listed beside the shipped ones, got {listed:?}"
    );
    for row in rows {
        let case = row.connection_type;
        let brief = brief_of(&router, row.connection_type).await;
        assert_eq!(
            brief.get("Description").and_then(Value::as_str),
            row.description,
            "case {case}: the brief must carry the description the registration stated, got \
             {brief}"
        );
        assert_eq!(
            brief["Capabilities"]["SupportedAuthenticationTypes"],
            json!(row.authentication_types),
            "case {case}: the brief must report the credentials the connector declared, got \
             {brief}"
        );
        // The same brief a read of that registered type is composed from.
        let read = describe(&router, row.connection_type).await;
        assert_eq!(
            brief.get("Capabilities"),
            Some(&brief_capabilities(&read, true)),
            "case {case}: a registered type's brief must agree with a read of it, got {brief} \
             and {read}"
        );
    }

    // A deleted registration leaves the listing: it reports the types the account holds NOW.
    ok(
        &router,
        "DeleteConnectionType",
        &json!({ "ConnectionType": "REST-invoices" }),
    )
    .await;
    let after = walk(&router, None).await;
    assert!(
        !after.contains(&"REST-invoices".to_string()),
        "a deleted type must leave the listing, got {after:?}"
    );
    assert_eq!(
        after
            .iter()
            .filter(|name| !shipped.contains(name))
            .cloned()
            .collect::<Vec<String>>(),
        vec!["REST-orders".to_string(), "REST-shipments".to_string()],
        "the registrations still held must still be listed, got {after:?}"
    );
    assert_eq!(
        after
            .iter()
            .filter(|name| shipped.contains(name))
            .cloned()
            .collect::<Vec<String>>(),
        shipped,
        "a registration and its deletion must not change what the service ships, got {after:?}"
    );
}

/// The continuation token is OPAQUE and bound to this listing: it discloses no registered
/// name, and a value this store did not mint for this listing names no position and is
/// refused with the class and the sentence the sibling listings refuse one with.
#[tokio::test]
async fn a_continuation_token_this_listing_did_not_mint_is_refused() {
    let router = emulator();
    register(&router, "REST-ledger", &["BASIC"], None).await;

    let first = list(&router, &json!({ "MaxResults": 1 })).await;
    let token = first["NextToken"]
        .as_str()
        .expect("a listing with types left over hands out a token")
        .to_string();
    for disclosed in ["REST-ledger", types_in(&first)[0].as_str()] {
        assert!(
            !token.contains(disclosed),
            "a continuation token must disclose no listed name, but {token:?} carries \
             {disclosed:?}"
        );
    }

    // The token of ANOTHER listing of this same store, taken from that listing itself.
    let other_listing = ok(&router, "GetResourcePolicies", &json!({})).await;
    let other_listing_token = other_listing["NextToken"]
        .as_str()
        .expect("the policy listing opens on a token of its own")
        .to_string();

    let scope = listing_scope("ListConnectionTypes", &[]);
    let minted_elsewhere = encode_page_token(&PageTokens::new(), &scope, "SLACK");
    let rows: Vec<(&str, String)> = vec![
        ("the name of the last type on the page", "SLACK".to_string()),
        ("a registered name", "REST-ledger".to_string()),
        ("not a token at all", "not-a-token".to_string()),
        (
            "a minted token with its last byte dropped",
            token[..token.len() - 2].to_string(),
        ),
        (
            "the shape of a minted token, with a chosen authenticator",
            ::hex::encode(
                [
                    vec![0_u8; service_common::page_tokens::AUTHENTICATOR_BYTES].as_slice(),
                    b"SLACK".as_slice(),
                ]
                .concat(),
            ),
        ),
        ("a token another store minted", minted_elsewhere),
        ("a token minted by another listing", other_listing_token),
    ];

    for (case, token) in rows {
        let (status, body) = call(
            &router,
            "ListConnectionTypes",
            &json!({ "MaxResults": 1, "NextToken": token }),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case}: a token this listing did not mint must be refused, got {status} with \
             {body}"
        );
        assert!(
            error_code(&body).ends_with("InvalidInputException"),
            "case {case}: expected the listing's InvalidInputException, got {}",
            error_code(&body)
        );
        assert_eq!(
            error_message(&body),
            TOKEN_REFUSAL,
            "case {case}: expected the sentence this class of refusal is worded with, got {body}"
        );
    }

    // The token the listing DID mint still resumes the walk it was minted for.
    let second = list(
        &router,
        &json!({ "MaxResults": 1, "NextToken": token.clone() }),
    )
    .await;
    assert_ne!(
        types_in(&second),
        types_in(&first),
        "a token this listing minted must resume the walk after the page it was minted on, \
         got {second}"
    );
}
