// SPDX-License-Identifier: CC0-1.0

//! `DeleteIntegrationAssociation` end to end over HTTP through the same `MultiServiceRouter`
//! the emulator serves with.
//!
//! RULE under test: the call removes the ONE integration association the pair
//! (`InstanceId`, `IntegrationAssociationId`) names and nothing else — afterwards the record
//! is gone from every reader of it (the listing, and the tagging plane that resolves its
//! ARN), every other association the instance holds is still there, and the
//! (`IntegrationType`, `IntegrationArn`) pair it occupied is free to be associated again. An
//! `InstanceId` the account does not hold and an `IntegrationAssociationId` the addressed
//! instance does not hold are both the service's 404 `ResourceNotFoundException`, and a
//! refused removal removes nothing.
//!
//! The rows span what the rule generalises over: the integration TYPE and the kind of
//! resource the association points at (a Lambda function, a Voice ID domain, a Cases domain,
//! an external application), whether the association carries tags, which of several
//! associations of one instance is the one removed, and the order they are removed in.
//!
//! The hop into Lambda a function target takes is not part of this suite: that needs Lambda
//! mounted beside this service, so it lives in
//! `core/router/tests/all/connect_integration_association_lambda_grant.rs`. With no Lambda to
//! ask, a function target is judged against nothing, which is why the rows carrying a
//! function ARN are stored here.

use serde_json::{json, Value};

use super::harness::{connect_managed, label, Answer, Connect, ABSENT_ID, RESOURCE_NOT_FOUND};

/// One association of the fixture: the integration type, the ARN of the resource it points
/// at, and the tags it is created with.
struct Row {
    case: &'static str,
    integration_type: &'static str,
    integration_arn: &'static str,
    tags: Option<Value>,
}

/// The fixture one instance is loaded with, in the order the rows are created.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a message processor function, untagged",
            integration_type: "MESSAGE_PROCESSOR",
            integration_arn: "arn:aws:lambda:us-east-1:000000000000:function:message-processor",
            tags: None,
        },
        Row {
            case: "a file scanner function, one tag",
            integration_type: "FILE_SCANNER",
            integration_arn: "arn:aws:lambda:us-east-1:000000000000:function:scanner",
            tags: Some(json!({ "env": "prod" })),
        },
        Row {
            case: "a Voice ID domain, two tags",
            integration_type: "VOICE_ID",
            integration_arn: "arn:aws:voiceid:us-east-1:000000000000:domain/EXAMPLE1234567890",
            tags: Some(json!({ "env": "staging", "team": "voice" })),
        },
        Row {
            case: "a Cases domain, untagged",
            integration_type: "CASES_DOMAIN",
            integration_arn: "arn:aws:cases:us-east-1:000000000000:domain/EXAMPLE1234567890",
            tags: None,
        },
        Row {
            case: "the same function under a second type",
            integration_type: "CALL_TRANSFER_CONNECTOR",
            integration_arn: "arn:aws:lambda:us-east-1:000000000000:function:message-processor",
            tags: None,
        },
    ]
}

/// The request body a row is created with.
fn body_of(row: &Row) -> Value {
    let mut body = json!({
        "IntegrationType": row.integration_type,
        "IntegrationArn": row.integration_arn,
    });
    if let Some(tags) = &row.tags {
        body["Tags"] = tags.clone();
    }
    body
}

/// `CreateIntegrationAssociation`: `PUT /instance/{InstanceId}/integration-associations`,
/// asserting success and handing back `(IntegrationAssociationId, IntegrationAssociationArn)`.
async fn associate(connect: &Connect, instance_id: &str, body: Value) -> (String, String) {
    let created = connect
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
    (
        created.body["IntegrationAssociationId"]
            .as_str()
            .unwrap_or_else(|| panic!("an IntegrationAssociationId, got {}", created.body))
            .to_string(),
        created.body["IntegrationAssociationArn"]
            .as_str()
            .unwrap_or_else(|| panic!("an IntegrationAssociationArn, got {}", created.body))
            .to_string(),
    )
}

/// `DeleteIntegrationAssociation`: `DELETE
/// /instance/{InstanceId}/integration-associations/{IntegrationAssociationId}`.
async fn disassociate(connect: &Connect, instance_id: &str, association_id: &str) -> Answer {
    connect
        .send_answer(
            "DELETE",
            &format!("/instance/{instance_id}/integration-associations/{association_id}"),
            None,
        )
        .await
}

/// The `IntegrationAssociationId`s the listing reports for `instance_id`.
async fn listed_ids(connect: &Connect, instance_id: &str) -> Vec<String> {
    let listed = connect
        .send_answer(
            "GET",
            &format!("/instance/{instance_id}/integration-associations"),
            None,
        )
        .await;
    assert_eq!(
        listed.status, 200,
        "ListIntegrationAssociations: got {} {}",
        listed.status, listed.body
    );
    listed.body["IntegrationAssociationSummaryList"]
        .as_array()
        .unwrap_or_else(|| panic!("a summary list, got {}", listed.body))
        .iter()
        .map(|summary| {
            summary["IntegrationAssociationId"]
                .as_str()
                .unwrap_or_else(|| panic!("a summary carries an id, got {summary}"))
                .to_string()
        })
        .collect()
}

/// RULE: the removal takes exactly the association the request names out of the instance —
/// the listing and the tagging plane both stop reporting it, every other association stays,
/// and the pair it held is free again.
#[tokio::test]
async fn a_removal_takes_exactly_the_named_association_out() {
    let connect = Connect::new();
    let (instance_id, _) = connect
        .create_instance(connect_managed("integration-removals"))
        .await;

    // The whole fixture on one instance, so each removal is one of several.
    let mut held: Vec<(&'static str, String, String, Value)> = Vec::new();
    for row in rows() {
        let body = body_of(&row);
        let (id, arn) = associate(&connect, &instance_id, body.clone()).await;
        held.push((row.case, id, arn, body));
    }
    let listed = listed_ids(&connect, &instance_id).await.len();
    assert_eq!(
        listed,
        rows().len(),
        "the instance holds one association per created row, got {listed}"
    );

    while let Some((case, id, arn, body)) = held.pop() {
        let removed = disassociate(&connect, &instance_id, &id).await;
        assert_eq!(
            removed.status, 200,
            "case {case:?}: DeleteIntegrationAssociation got {} {}",
            removed.status, removed.body
        );

        // Gone from the listing, while every association not yet removed is still there.
        let listed = listed_ids(&connect, &instance_id).await;
        assert!(
            !listed.contains(&id),
            "case {case:?}: the removed association is not listed, got {listed:?}"
        );
        for (other_case, other_id, _, _) in &held {
            assert!(
                listed.contains(other_id),
                "case {case:?}: {other_case:?} is still held, got {listed:?}"
            );
        }
        assert_eq!(
            listed.len(),
            held.len(),
            "case {case:?}: one removal removes one association, got {listed:?}"
        );

        // Gone from the tagging plane too: its ARN resolves to no resource afterwards,
        // whether it carried tags or not.
        let tags = connect.list_tags_for_resource(&arn).await;
        assert_eq!(
            tags.status, 404,
            "case {case:?}: ListTagsForResource of the removed ARN got {} {}",
            tags.status, tags.body
        );
        assert_eq!(
            tags.body["Message"],
            json!(RESOURCE_NOT_FOUND),
            "case {case:?}: got {}",
            tags.body
        );

        // A second removal of the same identifier names nothing: it is refused like any
        // other association this instance does not hold.
        let again = disassociate(&connect, &instance_id, &id).await;
        assert_eq!(
            again.status, 404,
            "case {case:?}: the second removal got {} {}",
            again.status, again.body
        );
        assert_eq!(
            again.body["Message"],
            json!(RESOURCE_NOT_FOUND),
            "case {case:?}: got {}",
            again.body
        );

        // The pair the removed association occupied is free: the identical create is served
        // again rather than refused as a duplicate, under a NEW identifier. It is removed
        // again so the rest of the walk counts only what it set up.
        let (recreated, _) = associate(&connect, &instance_id, body).await;
        assert_ne!(
            recreated, id,
            "case {case:?}: the recreated association is a record of its own"
        );
        let removed_again = disassociate(&connect, &instance_id, &recreated).await;
        assert_eq!(
            removed_again.status, 200,
            "case {case:?}: the recreated association is removed, got {} {}",
            removed_again.status, removed_again.body
        );
    }

    let left = listed_ids(&connect, &instance_id).await;
    assert!(
        left.is_empty(),
        "every association was removed, the instance still lists {left:?}"
    );
}

/// RULE (the refusals): a pair naming no association is the service's 404, and nothing the
/// instance holds is removed for it.
///
/// The rows span the ways the pair can name nothing: an instance the account does not hold
/// (whichever association id travels with it), an identifier of the minted form the instance
/// does not hold, and the identifier of an association of ANOTHER instance — which belongs to
/// the instance that holds it, not to the one addressed.
#[tokio::test]
async fn a_pair_naming_no_association_removes_nothing() {
    let connect = Connect::new();
    let (instance_id, _) = connect
        .create_instance(connect_managed("integration-removal-refusals"))
        .await;
    let (other_id, _) = connect
        .create_instance(connect_managed("integration-removal-other"))
        .await;

    let row = &rows()[0];
    let (held_id, held_arn) = associate(&connect, &instance_id, body_of(row)).await;
    let (other_association, _) = associate(&connect, &other_id, body_of(row)).await;

    let refusals = vec![
        (
            "an instance the account does not hold",
            ABSENT_ID.to_string(),
            held_id.clone(),
        ),
        (
            "an association identifier this instance does not hold",
            instance_id.clone(),
            ABSENT_ID.to_string(),
        ),
        (
            "an association of another instance",
            instance_id.clone(),
            other_association.clone(),
        ),
        (
            "both halves naming nothing",
            ABSENT_ID.to_string(),
            ABSENT_ID.to_string(),
        ),
    ];

    for (case, instance, association) in refusals {
        let refused = disassociate(&connect, &instance, &association).await;
        assert_eq!(
            refused.status, 404,
            "case {case:?}: expected HTTP 404, got {} {}",
            refused.status, refused.body
        );
        assert_eq!(
            refused.error_code, "ResourceNotFoundException",
            "case {case:?}: expected ResourceNotFoundException, got {:?} {}",
            refused.error_code, refused.body
        );
        assert_eq!(
            refused.body["Message"],
            json!(RESOURCE_NOT_FOUND),
            "case {case:?}: got {}",
            refused.body
        );

        // Nothing was removed on either instance.
        let listed = listed_ids(&connect, &instance_id).await;
        assert_eq!(
            listed,
            vec![held_id.clone()],
            "case {case:?}: the addressed instance still holds its association, got {listed:?}"
        );
        let listed_other = listed_ids(&connect, &other_id).await.len();
        assert_eq!(
            listed_other, 1,
            "case {case:?}: the other instance still holds its association, got {listed_other}"
        );
        // And the association still reads back through the tagging plane.
        let tags = connect
            .send_answer("GET", &format!("/tags/{}", label(&held_arn)), None)
            .await;
        assert_eq!(
            tags.status, 200,
            "case {case:?}: the held association's ARN still resolves, got {} {}",
            tags.status, tags.body
        );
    }
}
