// SPDX-License-Identifier: CC0-1.0

//! The ORDER `SearchTransitGatewayRoutes` resolves its request in, and the sentence it states a
//! parameter the request did not really carry with — driven over the wire the service speaks
//! (`ec2Query`, an `application/x-www-form-urlencoded` POST answered with XML).
//!
//! Two rules are under test.
//!
//! 1. THE ROUTE TABLE IS RESOLVED FIRST. `TransitGatewayRouteTableId` and `Filters` are both
//!    `@required` on this operation
//!    (`smithy_query(query="operation",operation="SearchTransitGatewayRoutes")`), and the
//!    recorded refusal of a search naming a route table the account does not hold with no
//!    filter at all is the route table's own `InvalidRouteTableID.NotFound` — so the table this
//!    search is OF is resolved, by the form of its id and then by its existence, BEFORE the
//!    request is answered for the absent `Filters` member. A client probing whether a table is
//!    still there is told that it is gone rather than that its request was malformed. Only once
//!    the table resolves is the filter list answered for, in the sentence EC2 states that
//!    member's own non-empty rule in.
//! 2. A PARAMETER THE REQUEST DID NOT REALLY CARRY IS THIS SURFACE'S OWN SENTENCE. EC2 words
//!    `MissingParameter` per API surface, and this operation's lists the member the request left
//!    out: `Missing required parameter in request: <Member>.`, naming the member as the model
//!    declares it. The same sentence answers a member the request left out ALTOGETHER and one it
//!    sent EMPTY, which is the same mistake, so the two sides of dispatch cannot word it
//!    differently.
//!
//! Every row runs against a route table this suite CREATES, so the "resolves" and "does not
//! resolve" halves are both reachable, and each refusal row is followed by the same search of
//! the real table succeeding — which is what shows the refusals were about the member each row
//! got wrong.

use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{call, element, emulator, error_code, error_message, filters};

/// The Region every call here is signed for.
const REGION: &str = "us-east-1";

/// A `(name, value)` form field.
fn p(name: &str, value: &str) -> (String, String) {
    (name.to_string(), value.to_string())
}

/// A well-formed transit gateway route table id this store holds no table for.
const ABSENT_ROUTE_TABLE: &str = "tgw-rtb-0a1b2c3d4e5f60718";

/// A short-form one, the other length EC2 prints an id in.
const ABSENT_SHORT_ROUTE_TABLE: &str = "tgw-rtb-0a1b2c3d";

/// Values that are no transit gateway route table id at all.
const MALFORMED_ROUTE_TABLES: [(&str, &str); 3] = [
    ("a non-hexadecimal suffix", "tgw-rtb-not-an-id"),
    ("a suffix of neither published length", "tgw-rtb-0a1b2c3d4e"),
    ("another transit gateway resource's id", "tgw-0a1b2c3d4e5f60718"),
];

/// The route table of a transit gateway created through the wire: the default ASSOCIATION route
/// table the create owes it ("we create a default transit gateway route table and use it as the
/// default association route table" — `CreateTransitGateway`).
async fn route_table(router: &MultiServiceRouter) -> String {
    let (status, body) = call(router, REGION, "CreateTransitGateway", &[]).await;
    assert_eq!(
        status, 200,
        "CreateTransitGateway must succeed, got {status} with body {body}"
    );
    element(&body, "associationDefaultRouteTableId")
        .expect("a gateway created with the documented defaults has an association route table")
}

/// One `SearchTransitGatewayRoutes` call.
async fn search(router: &MultiServiceRouter, params: &[(String, String)]) -> (u16, String) {
    call(router, REGION, "SearchTransitGatewayRoutes", params).await
}

/// The sentence this surface words for a parameter the request did not really carry, spelled
/// here independently of the service so the suite pins the WIRE text.
fn missing_in_request(member: &str) -> String {
    format!("Missing required parameter in request: {member}.")
}

/// RULE 1: the route table is resolved — its id's form, then its existence — before the absent
/// filter list is answered for, and the filter list's own sentence is answered only once the
/// table resolves.
#[tokio::test]
async fn the_route_table_is_resolved_before_the_absent_filters_are_answered_for() {
    let (router, _engine) = emulator();
    let held = route_table(&router).await;

    // (case, the route table id the request names, the code and the sentence expected)
    let mut rows: Vec<(String, String, String, String)> = vec![
        (
            "a route table the account does not hold".to_string(),
            ABSENT_ROUTE_TABLE.to_string(),
            ec2::state::INVALID_ROUTE_TABLE_ID_NOT_FOUND.to_string(),
            format!("Transit Gateway Route Table {ABSENT_ROUTE_TABLE} was deleted or does not exist."),
        ),
        (
            "a short-form route table the account does not hold".to_string(),
            ABSENT_SHORT_ROUTE_TABLE.to_string(),
            ec2::state::INVALID_ROUTE_TABLE_ID_NOT_FOUND.to_string(),
            format!(
                "Transit Gateway Route Table {ABSENT_SHORT_ROUTE_TABLE} was deleted or does not \
                 exist."
            ),
        ),
        (
            // The table resolves, so the request IS answered for the member it left out — in
            // the sentence EC2 states that member's own non-empty rule in.
            "a route table the account holds".to_string(),
            held.clone(),
            ec2::state::MISSING_PARAMETER.to_string(),
            ec2::state::FILTERS_CANNOT_BE_NULL_OR_EMPTY.to_string(),
        ),
    ];
    for (shape, value) in MALFORMED_ROUTE_TABLES {
        rows.push((
            format!("a route table id with {shape}"),
            value.to_string(),
            ec2::state::INVALID_ROUTE_TABLE_ID_MALFORMED.to_string(),
            format!("Invalid Transit Gateway Route Table id {value}."),
        ));
    }

    for (case, route_table_id, code, message) in rows {
        let (status, body) = search(&router, &[p("TransitGatewayRouteTableId", &route_table_id)]).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} with body {body}"
        );
        let answered = error_code(&body);
        assert_eq!(
            answered, code,
            "case {case:?}: expected the code {code:?}, got {answered:?} in {body}"
        );
        let answered = error_message(&body);
        assert_eq!(
            answered, message,
            "case {case:?}: expected {message:?}, got {answered:?}"
        );
    }

    // The same table, searched as the operation documents it: the refusals above were about the
    // member each row got wrong, and nothing in them stopped this search from answering.
    let mut params = vec![p("TransitGatewayRouteTableId", &held)];
    params.extend(filters(&[("type", &["static"])]));
    let (status, body) = search(&router, &params).await;
    assert_eq!(
        status, 200,
        "a complete search of the held table must answer, got {status} with body {body}"
    );
}

/// RULE 2: the route table the request did not really carry — left out altogether, or sent
/// empty — is EC2's `MissingParameter` in this surface's own sentence, whichever side of
/// dispatch resolved it.
#[tokio::test]
async fn a_route_table_the_request_did_not_carry_is_this_surfaces_own_sentence() {
    let (router, _engine) = emulator();

    // (case, the fields the request sends)
    let rows: Vec<(&str, Vec<(String, String)>)> = vec![
        ("the member left out altogether", filters(&[("type", &["static"])])),
        ("the member sent empty", {
            let mut params = vec![p("TransitGatewayRouteTableId", "")];
            params.extend(filters(&[("type", &["static"])]));
            params
        }),
        // Neither member carried: the table this search would be OF is the one the caller is
        // told about, because there is nothing to resolve the filters against.
        ("neither member carried", Vec::new()),
    ];

    for (case, params) in rows {
        let (status, body) = search(&router, &params).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} with body {body}"
        );
        let code = error_code(&body);
        assert_eq!(
            code,
            ec2::state::MISSING_PARAMETER,
            "case {case:?}: expected {}, got {code:?} in {body}",
            ec2::state::MISSING_PARAMETER
        );
        let message = error_message(&body);
        let expected = missing_in_request("TransitGatewayRouteTableId");
        assert_eq!(
            message, expected,
            "case {case:?}: expected {expected:?}, got {message:?}"
        );
    }
}

/// A PARAMETER NAME is caller text of any shape, so the reading that decides whether the
/// request carries a filter at all is total over it: a name whose bytes do not divide where the
/// filter prefix ends is answered, not crashed on.
///
/// The rows differ along WHERE a multi-byte character sits in the name — inside the prefix's
/// width, exactly at its end, and past it — and one row is a name that really does carry a
/// filter, so the reading still recognises one. Every row is answered the refusal the request
/// has earned (its route table resolves to nothing), which is what shows the gate ran.
#[tokio::test]
async fn a_parameter_name_of_any_shape_is_read_rather_than_crashed_on() {
    let (router, _engine) = emulator();

    for name in [
        // Six ASCII characters and a two-byte one, so the prefix's own width ends INSIDE a
        // character.
        "Filteré",
        "Filté.1.Name",
        // The prefix, with a multi-byte character straight after it.
        "Filter.é",
        // A name that is nothing like the member's.
        "Ωmega",
    ] {
        let params = vec![
            p("TransitGatewayRouteTableId", ABSENT_ROUTE_TABLE),
            p(name, "1"),
        ];
        let (status, body) = search(&router, &params).await;
        assert_eq!(
            status, 400,
            "case {name:?}: expected HTTP 400, got {status} with body {body}"
        );
        assert!(
            !error_code(&body).is_empty(),
            "case {name:?}: expected a refusal naming a code, got {body}"
        );
    }

    // The same reading still recognises a filter the request really carries: this one is
    // answered for its route table and never for an absent filter list.
    let mut params = vec![p("TransitGatewayRouteTableId", ABSENT_ROUTE_TABLE)];
    params.extend(filters(&[("type", &["static"])]));
    let (status, body) = search(&router, &params).await;
    assert_eq!(
        status, 400,
        "a filter the request carries: expected HTTP 400, got {status} with body {body}"
    );
    let code = error_code(&body);
    assert_eq!(
        code,
        ec2::state::INVALID_ROUTE_TABLE_ID_NOT_FOUND,
        "a filter the request carries: expected {}, got {code:?} in {body}",
        ec2::state::INVALID_ROUTE_TABLE_ID_NOT_FOUND
    );
}
