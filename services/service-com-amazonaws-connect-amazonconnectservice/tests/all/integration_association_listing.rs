// SPDX-License-Identifier: CC0-1.0

//! `ListIntegrationAssociations` end to end over HTTP through the same `MultiServiceRouter`
//! the emulator serves with.
//!
//! RULE under test: the listing reports the integration associations the addressed instance
//! holds, each projected to `IntegrationAssociationSummary` from the record the create
//! stored, in ascending association-id order, narrowed by the filters the request carries
//! (an `IntegrationType` keeps the associations made under that type, an `IntegrationArn`
//! those of that resource, and both together keep their intersection) and cut into
//! `MaxResults`-sized pages whose token walks the rest — the last page carrying none. An
//! instance holding no association reports the empty list, an `InstanceId` the account does
//! not hold is 404, a path label this service cannot read and a filter value in no catalog
//! are 400, and a `NextToken` this service did not issue is 400. It is a reporting
//! operation: listing changes nothing a later caller sees.
//!
//! The rows span what the rule generalises over: the integration TYPE (several modelled
//! values, including two associations sharing one type and two sharing one resource), which
//! filters a request carries, a filter that matches nothing, the page size (every size from
//! one to one past the number held, plus the absent page size) and the number of
//! associations the instance holds (none, and the whole fixture).

use serde_json::{json, Value};
use service_com_amazonaws_connect_amazonconnectservice::ops::types::INTEGRATION_TYPE_VALUES;
use service_com_amazonaws_connect_amazonconnectservice::state as connect_state;

use super::harness::{connect_managed, Answer, Connect, ABSENT_ID, RESOURCE_NOT_FOUND};

/// A Lambda function ARN: the target of the integration types whose resource is a function.
const FUNCTION_ARN: &str = "arn:aws:lambda:us-east-1:000000000000:function:message-processor";

/// A second function, so one type carries two associations.
const SECOND_FUNCTION_ARN: &str = "arn:aws:lambda:us-east-1:000000000000:function:second-processor";

/// A Voice ID domain: a target of another kind.
const VOICE_ID_DOMAIN_ARN: &str = "arn:aws:voiceid:us-east-1:000000000000:domain/EXAMPLE1234567890";

/// A Cases domain: a target of a third kind.
const CASES_DOMAIN_ARN: &str = "arn:aws:cases:us-east-1:000000000000:domain/EXAMPLE1234567890";

/// A resource no row associates, for a filter that names nothing the instance holds.
const UNASSOCIATED_ARN: &str = "arn:aws:lambda:us-east-1:000000000000:function:never-associated";

/// The fixture: one integration type and the ARN of the resource it points at per row.
///
/// Two rows share a type (two functions under `MESSAGE_PROCESSOR`) and two share a resource
/// (one function under two types), so a filter on either member keeps a strict subset.
const FIXTURE: [(&str, &str); 5] = [
    ("MESSAGE_PROCESSOR", FUNCTION_ARN),
    ("MESSAGE_PROCESSOR", SECOND_FUNCTION_ARN),
    ("FILE_SCANNER", FUNCTION_ARN),
    ("VOICE_ID", VOICE_ID_DOMAIN_ARN),
    ("CASES_DOMAIN", CASES_DOMAIN_ARN),
];

impl Connect {
    /// `CreateIntegrationAssociation`: `PUT /instance/{InstanceId}/integration-associations`,
    /// asserting success and handing back the identifier it minted.
    async fn associate_integration(
        &self,
        instance_id: &str,
        integration_type: &str,
        integration_arn: &str,
    ) -> String {
        let body = json!({
            "IntegrationType": integration_type,
            "IntegrationArn": integration_arn,
        });
        let created = self
            .send_answer(
                "PUT",
                &format!("/instance/{instance_id}/integration-associations"),
                Some(body.clone()),
            )
            .await;
        assert_eq!(
            created.status, 200,
            "CreateIntegrationAssociation {body}: got {} {}",
            created.status, created.body
        );
        created.body["IntegrationAssociationId"]
            .as_str()
            .unwrap_or_else(|| {
                panic!(
                    "CreateIntegrationAssociation answers an IntegrationAssociationId, got {}",
                    created.body
                )
            })
            .to_string()
    }

    /// `ListIntegrationAssociations`: `GET
    /// /instance/{InstanceId}/integration-associations{?query}`.
    async fn list_integration_associations(&self, instance_id: &str, query: &str) -> Answer {
        self.send_answer(
            "GET",
            &format!("/instance/{instance_id}/integration-associations{query}"),
            None,
        )
        .await
    }
}

/// The query string a listing is asked with: the modelled `@httpQuery` names of the two
/// filters and of the two pagination members
/// (`smithy_query(query="operation",operation="ListIntegrationAssociations")` -> `integrationType`,
/// `integrationArn`, `maxResults`, `nextToken`).
#[derive(Debug, Default, Clone)]
struct Query {
    integration_type: Option<String>,
    integration_arn: Option<String>,
    max_results: Option<i32>,
    next_token: Option<String>,
}

impl Query {
    fn of_type(integration_type: &str) -> Self {
        Self {
            integration_type: Some(integration_type.to_string()),
            ..Self::default()
        }
    }

    fn of_resource(integration_arn: &str) -> Self {
        Self {
            integration_arn: Some(integration_arn.to_string()),
            ..Self::default()
        }
    }

    fn and_type(mut self, integration_type: &str) -> Self {
        self.integration_type = Some(integration_type.to_string());
        self
    }

    fn page_of(size: i32) -> Self {
        Self {
            max_results: Some(size),
            ..Self::default()
        }
    }

    fn after(mut self, token: &str) -> Self {
        self.next_token = Some(token.to_string());
        self
    }

    /// The query string itself, with every value percent-encoded: an ARN carries `:` and `/`,
    /// which the request boundary decodes back before a handler reads the filter.
    fn render(&self) -> String {
        let mut params: Vec<String> = Vec::new();
        if let Some(integration_type) = &self.integration_type {
            params.push(format!("integrationType={}", encoded(integration_type)));
        }
        if let Some(integration_arn) = &self.integration_arn {
            params.push(format!("integrationArn={}", encoded(integration_arn)));
        }
        if let Some(max_results) = self.max_results {
            params.push(format!("maxResults={max_results}"));
        }
        if let Some(token) = &self.next_token {
            params.push(format!("nextToken={}", encoded(token)));
        }
        if params.is_empty() {
            String::new()
        } else {
            format!("?{}", params.join("&"))
        }
    }
}

/// One query-parameter value, with the characters an ARN carries percent-encoded.
fn encoded(value: &str) -> String {
    value
        .replace('%', "%25")
        .replace(':', "%3A")
        .replace('/', "%2F")
        .replace('&', "%26")
        .replace('=', "%3D")
}

/// The summaries a listing reported, in the order it reported them.
fn summaries(answer: &Answer) -> &Vec<Value> {
    answer.body["IntegrationAssociationSummaryList"]
        .as_array()
        .unwrap_or_else(|| {
            panic!(
                "a listing reports an IntegrationAssociationSummaryList, got {}",
                answer.body
            )
        })
}

/// The `IntegrationAssociationId`s a listing reported, in the order it reported them.
fn listed_ids(answer: &Answer) -> Vec<String> {
    summaries(answer)
        .iter()
        .map(|summary| {
            summary["IntegrationAssociationId"]
                .as_str()
                .unwrap_or_else(|| {
                    panic!("a summary reports its IntegrationAssociationId, got {summary}")
                })
                .to_string()
        })
        .collect()
}

/// The `NextToken` a listing reported, if it carried one.
fn next_token(answer: &Answer) -> Option<String> {
    answer.body["NextToken"].as_str().map(ToString::to_string)
}

/// An instance carrying the whole fixture, handing back its id, its ARN and the identifier
/// each row was stored under.
async fn instance_with_the_fixture(connect: &Connect, alias: &str) -> (String, String, Vec<String>) {
    let (instance_id, instance_arn) = connect.create_instance(connect_managed(alias)).await;
    let mut ids = Vec::new();
    for (integration_type, integration_arn) in FIXTURE {
        ids.push(
            connect
                .associate_integration(&instance_id, integration_type, integration_arn)
                .await,
        );
    }
    (instance_id, instance_arn, ids)
}

/// The identifiers of the fixture rows `keep` selects, in the order the listing reports them:
/// ascending association id.
fn expected_ids(ids: &[String], keep: impl Fn(usize) -> bool) -> Vec<String> {
    let mut selected: Vec<String> = ids
        .iter()
        .enumerate()
        .filter(|(index, _)| keep(*index))
        .map(|(_, id)| id.clone())
        .collect();
    selected.sort();
    selected
}

/// The fixture is written by hand, so it is pinned to the model's own value list: a row
/// naming a type the model does not declare is a stale fixture, not a failing emulator.
#[test]
fn every_fixture_row_names_a_modelled_integration_type() {
    for (integration_type, integration_arn) in FIXTURE {
        assert!(
            INTEGRATION_TYPE_VALUES.contains(&integration_type),
            "row {integration_type}/{integration_arn}: IntegrationType does not name it"
        );
    }
}

/// RULE: the listing reports every association the instance holds, in ascending
/// association-id order, each carrying exactly what the create stored — and reading it twice
/// reports the same set, because listing is a report and not a consumption.
#[tokio::test]
async fn a_listing_reports_every_stored_association_in_id_order() {
    let connect = Connect::new();
    let (instance_id, instance_arn, ids) =
        instance_with_the_fixture(&connect, "integration-listing").await;

    let listed = connect
        .list_integration_associations(&instance_id, "")
        .await;
    assert_eq!(
        listed.status, 200,
        "ListIntegrationAssociations got {} {}",
        listed.status, listed.body
    );
    let all = expected_ids(&ids, |_| true);
    let reported = listed_ids(&listed);
    assert_eq!(
        reported, all,
        "case {:?}: expected {all:?}, got {reported:?}",
        "every association, no filter"
    );
    assert_eq!(
        next_token(&listed),
        None,
        "case {:?}: the whole set fits one page, got {}",
        "every association, no filter",
        listed.body
    );

    // Each summary is the record the create stored, projected: the ARN hangs off the
    // instance's own, and the type and the resource are the ones the request carried.
    for (index, (integration_type, integration_arn)) in FIXTURE.iter().enumerate() {
        let id = &ids[index];
        let summary = summaries(&listed)
            .iter()
            .find(|summary| summary["IntegrationAssociationId"] == json!(id))
            .unwrap_or_else(|| {
                panic!("case {integration_type}: the listing reports {id}, got {reported:?}")
            });
        let expected_arn = format!("{instance_arn}/integration-association/{id}");
        assert_eq!(
            summary["IntegrationAssociationArn"],
            json!(expected_arn),
            "case {integration_type}: expected {expected_arn:?}, got {summary}"
        );
        assert_eq!(
            summary["InstanceId"],
            json!(instance_id),
            "case {integration_type}: expected InstanceId {instance_id:?}, got {summary}"
        );
        assert_eq!(
            summary["IntegrationType"],
            json!(integration_type),
            "case {integration_type}: expected that IntegrationType, got {summary}"
        );
        assert_eq!(
            summary["IntegrationArn"],
            json!(integration_arn),
            "case {integration_type}: expected {integration_arn:?}, got {summary}"
        );
        assert_eq!(
            summary["LastModifiedRegion"],
            json!("us-east-1"),
            "case {integration_type}: expected the request's Region, got {summary}"
        );
        assert!(
            summary.get("LastModifiedTime").is_some(),
            "case {integration_type}: expected a LastModifiedTime, got {summary}"
        );
    }

    // A report, not a consumption: the same call answers the same set.
    let again = connect
        .list_integration_associations(&instance_id, "")
        .await;
    assert_eq!(
        listed_ids(&again),
        all,
        "listing changes nothing a later caller sees, got {}",
        again.body
    );
}

/// RULE: each filter keeps the associations whose member it names, both together keep their
/// intersection, and a filter naming something the instance does not hold keeps none.
#[tokio::test]
async fn the_filters_keep_the_associations_they_name() {
    let connect = Connect::new();
    let (instance_id, _, ids) = instance_with_the_fixture(&connect, "integration-filters").await;

    // Each row: the query, and which fixture rows (by position) it keeps.
    let rows: Vec<(&str, Query, Vec<usize>)> = vec![
        ("no filter", Query::default(), vec![0, 1, 2, 3, 4]),
        (
            "a type two rows share",
            Query::of_type("MESSAGE_PROCESSOR"),
            vec![0, 1],
        ),
        ("a type one row carries", Query::of_type("VOICE_ID"), vec![3]),
        (
            "a modelled type nothing holds",
            Query::of_type("PINPOINT_APP"),
            vec![],
        ),
        (
            "a resource two rows share",
            Query::of_resource(FUNCTION_ARN),
            vec![0, 2],
        ),
        (
            "a resource one row carries",
            Query::of_resource(CASES_DOMAIN_ARN),
            vec![4],
        ),
        (
            "a resource nothing holds",
            Query::of_resource(UNASSOCIATED_ARN),
            vec![],
        ),
        (
            "both, naming one row",
            Query::of_resource(FUNCTION_ARN).and_type("FILE_SCANNER"),
            vec![2],
        ),
        (
            "both, naming a pair nothing holds",
            Query::of_resource(FUNCTION_ARN).and_type("VOICE_ID"),
            vec![],
        ),
    ];

    for (case, query, kept) in rows {
        let listed = connect
            .list_integration_associations(&instance_id, &query.render())
            .await;
        assert_eq!(
            listed.status, 200,
            "case {case:?}: {} got {} {}",
            query.render(),
            listed.status,
            listed.body
        );
        let expected = expected_ids(&ids, |index| kept.contains(&index));
        let reported = listed_ids(&listed);
        assert_eq!(
            reported, expected,
            "case {case:?}: expected {expected:?}, got {reported:?}"
        );
    }
}

/// RULE: a page holds at most the requested number of associations and its token walks the
/// rest, in the same ascending order, with the last page carrying no token — whatever page
/// size is asked for, including one past the number held.
#[tokio::test]
async fn a_page_holds_the_requested_size_and_its_token_walks_the_rest() {
    let connect = Connect::new();
    let (instance_id, _, ids) = instance_with_the_fixture(&connect, "integration-pages").await;
    let all = expected_ids(&ids, |_| true);

    for page_size in 1..=(all.len() + 1) {
        let case = format!("maxResults={page_size}");
        let mut walked: Vec<String> = Vec::new();
        let mut query = Query::page_of(
            i32::try_from(page_size).expect("a page size of the fixture's size fits an i32"),
        );
        // One request per page, bounded by one more than the number of pages the whole set
        // can be cut into, so a token that never clears fails the case instead of looping.
        for _ in 0..=all.len() {
            let listed = connect
                .list_integration_associations(&instance_id, &query.render())
                .await;
            assert_eq!(
                listed.status, 200,
                "case {case:?}: {} got {} {}",
                query.render(),
                listed.status,
                listed.body
            );
            let page = listed_ids(&listed);
            assert!(
                page.len() <= page_size,
                "case {case:?}: a page holds at most {page_size}, got {page:?}"
            );
            walked.extend(page);
            match next_token(&listed) {
                None => break,
                Some(token) => {
                    query = Query::page_of(
                        i32::try_from(page_size).expect("a page size fits an i32"),
                    )
                    .after(&token);
                }
            }
        }
        assert_eq!(
            walked, all,
            "case {case:?}: walking the pages reports the whole set once, got {walked:?}"
        );
    }

    // The absent page size pages the whole fixture at once: the default is the modelled
    // maximum of the page-size member, which is far above what this instance holds.
    let listed = connect
        .list_integration_associations(&instance_id, "")
        .await;
    assert_eq!(
        listed_ids(&listed),
        all,
        "case {:?}: expected the whole set, got {}",
        "no maxResults",
        listed.body
    );
    assert_eq!(
        next_token(&listed),
        None,
        "case {:?}: the last page carries no token, got {}",
        "no maxResults",
        listed.body
    );
}

/// RULE: an instance that has associated nothing reports the empty list rather than an
/// absent member or a failure — including one whose only create was refused.
#[tokio::test]
async fn an_instance_holding_no_association_reports_the_empty_list() {
    let connect = Connect::new();
    let (instance_id, _) = connect
        .create_instance(connect_managed("integration-empty"))
        .await;

    let listed = connect
        .list_integration_associations(&instance_id, "")
        .await;
    assert_eq!(
        listed.status, 200,
        "case {:?}: got {} {}",
        "an instance holding none", listed.status, listed.body
    );
    let reported = listed_ids(&listed);
    assert!(
        reported.is_empty(),
        "case {:?}: expected no association, got {reported:?}",
        "an instance holding none"
    );
    assert_eq!(
        next_token(&listed),
        None,
        "case {:?}: expected no token, got {}",
        "an instance holding none",
        listed.body
    );

    // A refused create stores nothing, so the listing still reports nothing.
    let refused = connect
        .send_answer(
            "PUT",
            &format!("/instance/{instance_id}/integration-associations"),
            Some(json!({ "IntegrationType": "MESSAGE_PROCESSORS", "IntegrationArn": FUNCTION_ARN })),
        )
        .await;
    assert_eq!(
        refused.status, 400,
        "case {:?}: expected the create to be refused, got {} {}",
        "after a refused create", refused.status, refused.body
    );
    let listed = connect
        .list_integration_associations(&instance_id, "")
        .await;
    let reported = listed_ids(&listed);
    assert!(
        reported.is_empty(),
        "case {:?}: expected no association, got {reported:?}",
        "after a refused create"
    );
}

/// RULE: a request this service cannot serve is refused with the modelled error its class
/// calls for — a label outside the identifier's modelled bound and a filter value in no
/// catalog and a cursor this service never issued are 400, and an identifier that names no
/// instance is 404 — and the instance's associations are untouched either way.
#[tokio::test]
async fn a_listing_the_service_cannot_serve_is_refused() {
    let connect = Connect::new();
    let (instance_id, _, ids) = instance_with_the_fixture(&connect, "integration-refusals").await;
    let all = expected_ids(&ids, |_| true);

    // Each row: the label the request addresses, its query, and the status, error code and
    // message the service answers with.
    struct Refusal {
        case: &'static str,
        label: String,
        query: String,
        status: u16,
        code: &'static str,
        message: &'static str,
    }

    let rows = vec![
        Refusal {
            case: "a label one past the identifier's modelled maximum",
            label: "i".repeat(101),
            query: String::new(),
            status: 400,
            code: "InvalidRequestException",
            message: "Instance id is not valid",
        },
        Refusal {
            case: "an integration type in no catalog",
            label: instance_id.clone(),
            query: Query::of_type("MESSAGE_PROCESSORS").render(),
            status: 400,
            code: "InvalidRequestException",
            message: "Invalid IntegrationType",
        },
        Refusal {
            case: "a differently cased integration type",
            label: instance_id.clone(),
            query: Query::of_type("message_processor").render(),
            status: 400,
            code: "InvalidRequestException",
            message: "Invalid IntegrationType",
        },
        Refusal {
            case: "a cursor this service never issued",
            label: instance_id.clone(),
            query: Query::default().after("not-a-token").render(),
            status: 400,
            code: "InvalidRequestException",
            message: connect_state::INVALID_NEXT_TOKEN_MESSAGE,
        },
        Refusal {
            case: "an identifier of the minted form that names no instance",
            label: ABSENT_ID.to_string(),
            query: String::new(),
            status: 404,
            code: "ResourceNotFoundException",
            message: RESOURCE_NOT_FOUND,
        },
        Refusal {
            case: "an absent instance with a filter",
            label: ABSENT_ID.to_string(),
            query: Query::of_resource(FUNCTION_ARN).render(),
            status: 404,
            code: "ResourceNotFoundException",
            message: RESOURCE_NOT_FOUND,
        },
    ];

    for row in rows {
        let refused = connect
            .list_integration_associations(&row.label, &row.query)
            .await;
        assert_eq!(
            refused.status, row.status,
            "case {:?}: expected HTTP {} for {:?}, got {} {}",
            row.case, row.status, row.query, refused.status, refused.body
        );
        assert_eq!(
            refused.error_code, row.code,
            "case {:?}: expected {}, got {:?} {}",
            row.case, row.code, refused.error_code, refused.body
        );
        assert_eq!(
            refused.body["Message"],
            json!(row.message),
            "case {:?}: expected {:?}, got {}",
            row.case,
            row.message,
            refused.body
        );
    }

    // A page size outside the modelled `@range` of the member's own shape (`MaxResult100`,
    // range 1..100) is refused by the boundary in front of the handlers, which names its own
    // validation shape rather than one of this operation's modelled errors.
    for page_size in [0, 101] {
        let refused = connect
            .list_integration_associations(&instance_id, &Query::page_of(page_size).render())
            .await;
        assert_eq!(
            refused.status, 400,
            "case maxResults={page_size}: expected HTTP 400, got {} {}",
            refused.status, refused.body
        );
        assert!(
            refused.error_code.starts_with("ValidationException"),
            "case maxResults={page_size}: expected the boundary's validation shape, got {:?} {}",
            refused.error_code,
            refused.body
        );
    }

    // Every refusal above left the instance holding exactly what it held.
    let listed = connect
        .list_integration_associations(&instance_id, "")
        .await;
    assert_eq!(
        listed_ids(&listed),
        all,
        "a refused listing changes nothing, got {}",
        listed.body
    );
}
