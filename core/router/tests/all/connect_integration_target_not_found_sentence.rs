// SPDX-License-Identifier: CC0-1.0

//! WHICH SENTENCE Amazon Connect's `ResourceNotFoundException` carries when the resource it
//! could not resolve belongs to ANOTHER service, across the two services that own the two
//! halves: Amazon Connect refuses the association, AWS Lambda owns the function the
//! `IntegrationArn` points at.
//!
//! RULE: **a refusal about a resource of another service that a request REFERENCED by its
//! ARN, and whose owning service states it holds no such thing, carries the fixed sentence
//! `Specified resource not found` — entirely fixed text, quoting nothing the request carried
//! — while a refusal about a resource of Amazon Connect's OWN carries that service's own
//! not-found sentence.** The status (404) and the modelled error shape
//! (`ResourceNotFoundException`) are the same either way, so the sentence is the whole
//! difference, and it follows the OWNER of the missing resource rather than the operation's
//! name or the integration type that named it.
//!
//! The rows span what the rule generalises over: the integration TYPE whose target is a
//! function, the form the function's ARN takes (the Region and the account it names, a
//! version qualifier) and how it misses a function Lambda does hold; the contrast rows cross
//! the owner — the same operation refusing a resource of Amazon Connect's own, and a target
//! of a kind no other service states anything about, which is not resolved at all.
//!
//! The harness is the one the grant suite beside this one stands up, so both suites drive the
//! same two services over one shared engine.

use crate::connect_integration_association_lambda_grant::{
    associate, build_router, call, create_function, create_instance, held_associations,
    policy_statements, ACCOUNT, REFERENCED_RESOURCE_NOT_FOUND, REGION,
};

/// The sentence Amazon Connect states for a resource of ITS OWN that it could not resolve —
/// an instance identifier this account was never given. Written out here rather than read off
/// the implementation, so the suite pins the text itself.
const OWN_RESOURCE_NOT_FOUND: &str = "Resource not found";

/// An `InstanceId` of the form Amazon Connect mints that names no instance.
const ABSENT_INSTANCE_ID: &str = "11111111-2222-3333-4444-555555555555";

/// The one function Lambda really holds in every test here, so a refusal is about the ARN the
/// row named rather than about an emulator holding no functions at all.
const HELD_FUNCTION: &str = "message-processor";

/// RULE: a function Lambda states it does not hold is 404 `ResourceNotFoundException`
/// carrying the referenced-resource sentence, whichever integration type named it and
/// whatever form its ARN takes — and nothing is persisted: no association on the instance and
/// no grant on the function Lambda does hold.
#[tokio::test]
async fn an_absent_integration_target_states_the_referenced_resource_sentence() {
    let (router, engine) = build_router();
    let (instance_id, _) = create_instance(&router, "absent-target-sentence").await;
    create_function(&router, HELD_FUNCTION).await;

    // (case, the integration type, the ARN of the function the row names)
    let rows = [
        (
            "a message processor Lambda holds nothing under",
            "MESSAGE_PROCESSOR",
            format!("arn:aws:lambda:{REGION}:{ACCOUNT}:function:never-created"),
        ),
        (
            "a file scanner, so the sentence follows the target rather than the type",
            "FILE_SCANNER",
            format!("arn:aws:lambda:{REGION}:{ACCOUNT}:function:absent-scanner"),
        ),
        (
            "a call transfer connector naming an absent function",
            "CALL_TRANSFER_CONNECTOR",
            format!("arn:aws:lambda:{REGION}:{ACCOUNT}:function:absent-connector"),
        ),
        (
            "a function of another Region",
            "MESSAGE_PROCESSOR",
            format!("arn:aws:lambda:eu-west-2:{ACCOUNT}:function:never-created"),
        ),
        (
            "a function of another account",
            "MESSAGE_PROCESSOR",
            format!("arn:aws:lambda:{REGION}:123456789012:function:never-created"),
        ),
        (
            "a published version of an absent function",
            "MESSAGE_PROCESSOR",
            format!("arn:aws:lambda:{REGION}:{ACCOUNT}:function:never-created:4"),
        ),
        (
            "a name one character off the held function's",
            "MESSAGE_PROCESSOR",
            format!("arn:aws:lambda:{REGION}:{ACCOUNT}:function:message-processo"),
        ),
        (
            "a name the held function's is a prefix of",
            "MESSAGE_PROCESSOR",
            format!("arn:aws:lambda:{REGION}:{ACCOUNT}:function:message-processor-two"),
        ),
    ];

    for (case, integration_type, integration_arn) in rows {
        let refused = associate(&router, &instance_id, integration_type, &integration_arn).await;
        assert_eq!(
            refused.status, 404,
            "case {case:?}: expected HTTP 404 for {integration_arn}, got {} {}",
            refused.status, refused.body
        );
        assert_eq!(
            refused.error_code, "ResourceNotFoundException",
            "case {case:?}: expected ResourceNotFoundException, got {:?} {}",
            refused.error_code, refused.body
        );
        let actual = refused.body["Message"].as_str().unwrap_or_default();
        assert_eq!(
            actual, REFERENCED_RESOURCE_NOT_FOUND,
            "case {case:?}: expected {REFERENCED_RESOURCE_NOT_FOUND:?}, got {actual:?}"
        );
        // The sentence has no variable part, so neither the ARN the request carried nor the
        // instance it addressed is quoted back.
        let whole = refused.body.to_string();
        assert!(
            !whole.contains(&integration_arn) && !whole.contains(&instance_id),
            "case {case:?}: this refusal quotes nothing the request carried, got {whole}"
        );

        let stored = held_associations(&engine, &instance_id);
        assert_eq!(
            stored, 0,
            "case {case:?}: a refused create stores nothing, the instance holds {stored}"
        );
        assert!(
            policy_statements(&router, HELD_FUNCTION).await.is_none(),
            "case {case:?}: a refused create grants nothing on the function Lambda holds"
        );
    }

    // The same request against the function Lambda DOES hold is served: the rows above were
    // refused for the absent target, not for the shape of the request.
    let held_arn = format!("arn:aws:lambda:{REGION}:{ACCOUNT}:function:{HELD_FUNCTION}");
    let created = associate(&router, &instance_id, "MESSAGE_PROCESSOR", &held_arn).await;
    assert_eq!(
        created.status, 200,
        "the held function is associated, got {} {}",
        created.status, created.body
    );
    assert_eq!(
        held_associations(&engine, &instance_id),
        1,
        "the served create stored its association"
    );
}

/// RULE (the other half): the sentence follows the OWNER of the resource that is missing — the
/// same operation refusing a resource of Amazon Connect's own states Connect's own sentence,
/// and a target of a kind no other service states anything about is not resolved at all, so it
/// is stored rather than refused.
#[tokio::test]
async fn the_sentence_follows_the_service_that_owns_the_missing_resource() {
    let (router, engine) = build_router();
    let (instance_id, _) = create_instance(&router, "owner-of-the-miss").await;
    create_function(&router, HELD_FUNCTION).await;

    // Amazon Connect's own resource: an instance identifier the account was never given,
    // named by the very same operation, with a target Lambda really holds.
    let held_arn = format!("arn:aws:lambda:{REGION}:{ACCOUNT}:function:{HELD_FUNCTION}");
    let refused = associate(&router, ABSENT_INSTANCE_ID, "MESSAGE_PROCESSOR", &held_arn).await;
    assert_eq!(
        refused.status, 404,
        "an absent instance: expected HTTP 404, got {} {}",
        refused.status, refused.body
    );
    assert_eq!(
        refused.error_code, "ResourceNotFoundException",
        "an absent instance: expected ResourceNotFoundException, got {:?} {}",
        refused.error_code, refused.body
    );
    let actual = refused.body["Message"].as_str().unwrap_or_default();
    assert_eq!(
        actual, OWN_RESOURCE_NOT_FOUND,
        "an absent instance: expected {OWN_RESOURCE_NOT_FOUND:?}, got {actual:?}"
    );

    // The two sentences are not the same string, which is what the rule rests on.
    assert_ne!(
        OWN_RESOURCE_NOT_FOUND, REFERENCED_RESOURCE_NOT_FOUND,
        "the two not-found sentences differ"
    );

    // A target of a kind no other service states anything about: nothing resolves it, so the
    // reference is stored as it stands even though nothing holds such a domain.
    let rows = [
        (
            "a Voice ID domain nothing holds",
            "VOICE_ID",
            format!("arn:aws:voiceid:{REGION}:{ACCOUNT}:domain/EXAMPLE1234567890"),
        ),
        (
            "an Amazon Connect Cases domain nothing holds",
            "CASES_DOMAIN",
            format!("arn:aws:cases:{REGION}:{ACCOUNT}:domain/EXAMPLE1234567890"),
        ),
        (
            "a Lambda LAYER, not a function",
            "APPLICATION",
            format!("arn:aws:lambda:{REGION}:{ACCOUNT}:layer:shared:1"),
        ),
    ];
    let expected_stored = rows.len();
    for (case, integration_type, integration_arn) in rows {
        let created = associate(&router, &instance_id, integration_type, &integration_arn).await;
        assert_eq!(
            created.status, 200,
            "case {case:?}: expected the reference to be stored, got {} {}",
            created.status, created.body
        );
    }
    let held = held_associations(&engine, &instance_id);
    assert_eq!(
        held, expected_stored,
        "the instance holds one association per stored reference, got {held}"
    );

    // And the instance the rows above were created on is still served: the refusal of the
    // absent instance changed nothing.
    let read = call(
        &router,
        "connect",
        "GET",
        &format!("/instance/{instance_id}"),
        None,
    )
    .await;
    assert_eq!(
        read.body["Instance"]["Id"].as_str(),
        Some(instance_id.as_str()),
        "the instance still reads back, got {}",
        read.body
    );
    assert_eq!(
        read.status, 200,
        "DescribeInstance got {} {}",
        read.status, read.body
    );
    // The absent-instance row is not a row the store quietly took: nothing was created under
    // that identifier.
    assert_eq!(
        held_associations(&engine, ABSENT_INSTANCE_ID),
        0,
        "the absent instance holds nothing"
    );
}
