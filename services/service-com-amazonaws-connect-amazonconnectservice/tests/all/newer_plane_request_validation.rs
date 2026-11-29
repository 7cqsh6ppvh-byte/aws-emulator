// SPDX-License-Identifier: CC0-1.0

//! WHEN this service's newer operations judge a request's values, and HOW they word the
//! refusal, driven over HTTP through the same `MultiServiceRouter` the emulator serves with.
//!
//! RULE under test, in three halves:
//!
//! * RESOLUTION BEFORE THE EDGE: an operation that resolves the resource an input member names
//!   reports a resource it cannot resolve as a 404 `ResourceNotFoundException`, and the
//!   member's own modelled `@length` bound is not enforced ahead of that lookup — so a value
//!   past the bound is still answered as the missing resource it names (404), not as a
//!   malformed request (400), and the refusal names the resource TYPE and never the identifier
//!   the caller sent. A filter value the service ACCEPTS likewise never shortens the walk: it
//!   reaches the lookup, whatever the model's own (stale) enum says.
//! * THE ENVELOPE: a value outside the set or the bound its member admits is refused 400 in the
//!   validation envelope under one of the operation's OWN modelled errors, naming the member
//!   path the request carried the value under and the rule it broke — the accepted value set,
//!   or the modelled minimum — and quoting NOTHING the caller sent.
//! * THE MEMBER: the text of a failure travels in the member the stack serving that operation
//!   carries it in — lowercase `message` for the test-case and data-table operations, `Message`
//!   for the contact operations beside them.
//!
//! Each suite is driven over a TABLE spanning what its rule generalises over (the length and
//! form of an identifier, every accepted and several refused status values, both ends of the
//! page-size bound and one past each) rather than over the one recorded row.

use std::collections::BTreeMap;
use std::time::{Duration, SystemTime};

use serde_json::{json, Value};
use service_com_amazonaws_connect_amazonconnectservice::state::{
    self as connect_state, TestCaseExecutionRecord, MAX_RESULT_100_MINIMUM,
    SPECIFIED_RESOURCE_NOT_FOUND_MESSAGE, TEST_CASE_EXECUTION_STATUS_VALUES,
};

use super::harness::{connect_managed, Answer, Connect};

/// An identifier of the form this service mints that names nothing, so a row can address a
/// resource that was never stored.
const ABSENT_ID: &str = "11111111-2222-3333-4444-555555555555";

/// The modelled `@length` maximum of `com.amazonaws.connect#ContactId`
/// (`smithy_query(query="shape",shape="ContactId")` -> length min 1 max 256): the bound a row
/// sits on, one past and far past.
const CONTACT_ID_MAX_LENGTH: usize = 256;

/// The modelled `@range` maximum of `com.amazonaws.connect#MaxResult100`
/// (`smithy_query(query="shape",shape="MaxResult100")` -> range min 1 max 100).
const MAX_RESULT_100_MAXIMUM: i32 = 100;

/// The type a `StopContactMediaProcessing` 404 names for a value that was LOOKED UP and found
/// nothing: the kind of resource.
const CONTACT_RESOURCE_TYPE: &str = "CONTACT";

/// The type that same 404 names for a value no contact could carry: the input member, whose
/// own bound is what the value broke.
const CONTACT_ID_MEMBER_TYPE: &str = "ContactId";

/// The error type the layer in front of this service's handlers names in `x-amzn-errortype`
/// when it refuses a value in the validation envelope: that layer's own validation shape, in the
/// form it names a shape in — the name, then the locator of the namespace that declares it. This
/// model declares the shape for no operation; the recorded refusals that carry that envelope
/// name it all the same.
const VALIDATION_ERROR_TYPE: &str =
    "ValidationException:http://internal.amazon.com/coral/com.amazon.coral.validate/";

/// The shape that same refusal names in the body, which stays bare.
const VALIDATION_SHAPE: &str = "ValidationException";

/// The error shape the gateway in front of these operations names when it refuses a request
/// body it could not read against the model, before the request reaches the service at all.
const BODY_REJECTION_SHAPE: &str = "BadRequestException";

/// The `message` member of an answered error, whichever of the two keys this service's stacks
/// carry it in — so a suite asserting the SENTENCE does not also have to assert the key (which
/// [`the_failure_text_travels_in_the_member_the_operation_carries_it_in`] does on its own).
fn sentence_of(body: &Value) -> String {
    body.get("message")
        .or_else(|| body.get("Message"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// `StopContactMediaProcessing`: `POST /contact/stop-contact-media-processing`.
async fn stop_media_processing(connect: &Connect, instance_id: &str, contact_id: &str) -> Answer {
    connect
        .send_answer(
            "POST",
            "/contact/stop-contact-media-processing",
            Some(json!({ "InstanceId": instance_id, "ContactId": contact_id })),
        )
        .await
}

/// `ListTestCaseExecutions`: `GET /test-case-executions/{InstanceId}` plus a query string.
async fn list_executions(connect: &Connect, instance_id: &str, query: &str) -> Answer {
    connect
        .send_answer(
            "GET",
            &format!("/test-case-executions/{instance_id}{query}"),
            None,
        )
        .await
}

/// `EvaluateDataTableValues`: `POST /data-tables/{InstanceId}/{DataTableId}/values/evaluate`
/// plus a query string, with the one complete `Values` set the operation requires.
async fn evaluate_values(connect: &Connect, instance_id: &str, query: &str) -> Answer {
    connect
        .send_answer(
            "POST",
            &format!("/data-tables/{instance_id}/{ABSENT_ID}/values/evaluate{query}"),
            Some(json!({
                "Values": [{
                    "AttributeNames": ["price"],
                    "PrimaryValues": [{ "AttributeName": "sku", "Value": "a" }],
                }],
            })),
        )
        .await
}

/// A live instance with its default flows, and a chat contact started in it: the one contact
/// this store holds, so a row can address a contact that EXISTS as well as ones that do not.
async fn instance_with_a_chat(connect: &Connect, alias: &str) -> (String, String) {
    let (instance_id, _) = connect.create_instance(connect_managed(alias)).await;
    let contact_id = started_chat(connect, &instance_id).await.1;
    (instance_id, contact_id)
}

/// One more chat started in `instance_id`, as `(the flow it was started on, its ContactId)`.
async fn started_chat(connect: &Connect, instance_id: &str) -> (String, String) {
    let flows = connect
        .send_answer(
            "GET",
            &format!("/contact-flows-summary/{instance_id}?contactFlowTypes=CONTACT_FLOW"),
            None,
        )
        .await;
    assert_eq!(
        flows.status, 200,
        "ListContactFlows {instance_id}: got {} {}",
        flows.status, flows.body
    );
    let flow_id = flows.body["ContactFlowSummaryList"][0]["Id"]
        .as_str()
        .unwrap_or_else(|| panic!("the instance has no CONTACT_FLOW flow: {}", flows.body))
        .to_string();
    let started = connect
        .send_answer(
            "PUT",
            "/contact/chat",
            Some(json!({
                "InstanceId": instance_id,
                "ContactFlowId": flow_id,
                "ParticipantDetails": { "DisplayName": "Customer Pat" },
            })),
        )
        .await;
    assert_eq!(
        started.status, 200,
        "StartChatContact: got {} {}",
        started.status, started.body
    );
    let contact_id = started.body["ContactId"]
        .as_str()
        .unwrap_or_else(|| panic!("no ContactId: {}", started.body))
        .to_string();
    (flow_id, contact_id)
}

/// Whether the store records `contact_id`'s in-flight media processing as stopped — read out of
/// the same shared engine the handlers write, so a suite can see what a stop really did.
fn media_processing_stopped(connect: &Connect, instance_id: &str, contact_id: &str) -> bool {
    let state = connect_state::service_state(connect.engine())
        .expect("the shared in-memory engine carries this service's store");
    let store = state.lock();
    store
        .instances
        .get(instance_id)
        .and_then(|instance| instance.chat_contacts.get(contact_id))
        .unwrap_or_else(|| panic!("the store holds the contact {contact_id}"))
        .media_processing_stopped
}

/// RULE (resolution before the edge): `StopContactMediaProcessing` resolves the contact its
/// members name and reports the TYPE of what it could not resolve, whatever the length or form
/// of the identifier the request carried — so a `ContactId` past its modelled bound is a 404,
/// not a 400 quoting the 257 characters back. Which type the 404 names follows that bound: a
/// value no contact could carry names the input MEMBER, and a value that was looked up and
/// found nothing names the KIND of resource.
///
/// The rows span what the rule generalises over: the contact that EXISTS, an identifier of the
/// minted form that names none, both ends of the modelled `@length` bound (1 and 256
/// characters), one past it and far past it, a name that is not an identifier, and an instance
/// this account does not hold.
#[tokio::test]
async fn the_contact_lookup_decides_the_refusal_rather_than_the_modelled_bound() {
    let connect = Connect::new();
    let (instance_id, contact_id) = instance_with_a_chat(&connect, "media-processing").await;

    // A contact this instance holds: the stop is served and is backed by the contact's own
    // record, and a repeat of it is served again and leaves that record as it was.
    assert!(
        !media_processing_stopped(&connect, &instance_id, &contact_id),
        "a chat processes its own messages until a stop says otherwise"
    );
    for attempt in ["the first stop", "a repeated stop"] {
        let answer = stop_media_processing(&connect, &instance_id, &contact_id).await;
        assert_eq!(
            answer.status, 200,
            "case {attempt:?}: expected HTTP 200, got {} {}",
            answer.status, answer.body
        );
        assert!(
            media_processing_stopped(&connect, &instance_id, &contact_id),
            "case {attempt:?}: the stop is recorded on the contact it named"
        );
    }
    // The stop belongs to the contact it named: no other contact of the instance carries it.
    let (_, other_contact) = started_chat(&connect, &instance_id).await;
    assert!(
        !media_processing_stopped(&connect, &instance_id, &other_contact),
        "another contact of the same instance is untouched by that stop"
    );

    // `(the instance addressed, the contact addressed, the type the 404 names)`.
    let unresolvable: Vec<(&str, String, String, &str)> = vec![
        (
            "an identifier of the minted form that names no contact",
            instance_id.clone(),
            ABSENT_ID.to_string(),
            CONTACT_RESOURCE_TYPE,
        ),
        (
            "one character, the modelled minimum",
            instance_id.clone(),
            "c".to_string(),
            CONTACT_RESOURCE_TYPE,
        ),
        (
            "256 characters, the modelled maximum",
            instance_id.clone(),
            "k".repeat(CONTACT_ID_MAX_LENGTH),
            CONTACT_RESOURCE_TYPE,
        ),
        (
            "a name, not an identifier",
            instance_id.clone(),
            "pats-chat".to_string(),
            CONTACT_RESOURCE_TYPE,
        ),
        (
            "the contact of this instance in upper case",
            instance_id.clone(),
            contact_id.to_ascii_uppercase(),
            CONTACT_RESOURCE_TYPE,
        ),
        (
            "a contact of an instance this account does not hold",
            ABSENT_ID.to_string(),
            contact_id.clone(),
            CONTACT_RESOURCE_TYPE,
        ),
        (
            "257 characters, one past the modelled maximum",
            instance_id.clone(),
            "k".repeat(CONTACT_ID_MAX_LENGTH + 1),
            CONTACT_ID_MEMBER_TYPE,
        ),
        (
            "far past the modelled maximum",
            instance_id.clone(),
            "k".repeat(CONTACT_ID_MAX_LENGTH * 4),
            CONTACT_ID_MEMBER_TYPE,
        ),
    ];
    for (case, instance, contact, resource_type) in unresolvable {
        let answer = stop_media_processing(&connect, &instance, &contact).await;
        let actual = sentence_of(&answer.body);
        let expected = format!("Resource not found of Type: {resource_type}");
        assert_eq!(
            answer.status, 404,
            "case {case:?}: expected HTTP 404, got {} {}",
            answer.status, answer.body
        );
        assert_eq!(
            answer.error_code, "ResourceNotFoundException",
            "case {case:?}: expected ResourceNotFoundException, got {:?} {}",
            answer.error_code, answer.body
        );
        assert_eq!(
            actual, expected,
            "case {case:?}: expected {expected:?}, got {actual:?}"
        );
        // The sentence names the TYPE, so the rejected identifier is not reflected back. Only
        // an identifier long enough not to occur in that sentence by accident is checked.
        if contact.len() >= 4 {
            assert!(
                !answer.body.to_string().contains(contact.as_str()),
                "case {case:?}: this refusal quotes no identifier, got {}",
                answer.body
            );
        }
    }

    // `ContactId` is not modelled `@required`, so a request may name no contact at all: that
    // addresses nothing to resolve and is the malformed request it is, not a resource that
    // happens to be missing.
    for (case, contact) in [
        ("no contact", ""),
        ("a contact of whitespace", "   "),
    ] {
        let answer = stop_media_processing(&connect, &instance_id, contact).await;
        assert_eq!(
            answer.status, 400,
            "case {case:?}: expected HTTP 400, got {} {}",
            answer.status, answer.body
        );
        assert_eq!(
            answer.error_code, "InvalidRequestException",
            "case {case:?}: expected InvalidRequestException, got {:?} {}",
            answer.error_code, answer.body
        );
    }
}

/// RULE (an accepted value reaches the lookup; a refused one is the envelope): every status
/// this service accepts — the five the model's enum carries AND the `PROCESSING` the recorded
/// service enumerates — passes validation and is answered by the instance lookup, while a
/// value outside that set is refused 400 in the validation envelope naming the member path,
/// the whole accepted set, and nothing the caller sent.
#[tokio::test]
async fn an_accepted_status_reaches_the_instance_lookup_and_any_other_is_the_envelope() {
    let connect = Connect::new();

    for status in TEST_CASE_EXECUTION_STATUS_VALUES {
        let answer = list_executions(&connect, ABSENT_ID, &format!("?status={status}")).await;
        let actual = sentence_of(&answer.body);
        assert_eq!(
            answer.status, 404,
            "status {status:?}: expected the instance lookup's HTTP 404, got {} {}",
            answer.status, answer.body
        );
        assert_eq!(
            answer.error_code, "ResourceNotFoundException",
            "status {status:?}: expected ResourceNotFoundException, got {:?} {}",
            answer.error_code, answer.body
        );
        assert_eq!(
            actual, SPECIFIED_RESOURCE_NOT_FOUND_MESSAGE,
            "status {status:?}: expected the documented not-found sentence, got {actual:?}"
        );
    }

    let expected_envelope = format!(
        "1 validation error detected: Value at 'status' failed to satisfy constraint: \
         Member must satisfy enum value set: [{}]",
        TEST_CASE_EXECUTION_STATUS_VALUES.join(", ")
    );
    let refused = [
        ("a value of no stack", "FINISHED"),
        ("an accepted value in lower case", "processing"),
        ("an accepted value misspelled", "IN-PROGRESS"),
        ("a value of another service's enum", "COMPLETED"),
    ];
    for (case, status) in refused {
        let answer = list_executions(&connect, ABSENT_ID, &format!("?status={status}")).await;
        let actual = sentence_of(&answer.body);
        assert_eq!(
            answer.status, 400,
            "case {case:?}: expected HTTP 400, got {} {}",
            answer.status, answer.body
        );
        assert_eq!(
            answer.error_code, VALIDATION_ERROR_TYPE,
            "case {case:?}: expected {VALIDATION_ERROR_TYPE}, got {:?} {}",
            answer.error_code, answer.body
        );
        assert_eq!(
            answer.body["__type"], json!(VALIDATION_SHAPE),
            "case {case:?}: the body names the shape bare, got {}",
            answer.body
        );
        assert_eq!(
            actual, expected_envelope,
            "case {case:?}: expected {expected_envelope:?}, got {actual:?}"
        );
        assert!(
            !answer.body.to_string().contains(status),
            "case {case:?}: the envelope quotes no rejected value, got {}",
            answer.body
        );
    }
}

/// RULE (the page-size bound, in each operation's own words): a `MaxResults` outside the bound
/// its member admits is refused 400 at either end — `ListTestCaseExecutions` in its own two
/// sentences, `EvaluateDataTableValues` in the validation envelope — and a value inside the
/// bound reaches the instance lookup, with no refusal quoting the value the caller sent.
///
/// The rows walk both published bounds and one past each, which is what the rule generalises
/// over.
#[tokio::test]
async fn the_page_size_bound_is_refused_in_each_operations_own_words() {
    let connect = Connect::new();

    // `(the case, the page size, the sentence each operation states for it)`.
    let refused: Vec<(&str, i32, String, String)> = vec![
        (
            "the modelled minimum less one",
            MAX_RESULT_100_MINIMUM - 1,
            format!("MaxResults must be at least {MAX_RESULT_100_MINIMUM}"),
            format!(
                "1 validation error detected: Value at 'maxResults' failed to satisfy \
                 constraint: Member must have value greater than or equal to \
                 {MAX_RESULT_100_MINIMUM}"
            ),
        ),
        (
            "a negative page size",
            -7,
            format!("MaxResults must be at least {MAX_RESULT_100_MINIMUM}"),
            format!(
                "1 validation error detected: Value at 'maxResults' failed to satisfy \
                 constraint: Member must have value greater than or equal to \
                 {MAX_RESULT_100_MINIMUM}"
            ),
        ),
        (
            "one past the modelled maximum",
            MAX_RESULT_100_MAXIMUM + 1,
            format!("MaxResults cannot exceed {MAX_RESULT_100_MAXIMUM}"),
            format!(
                "1 validation error detected: Value at 'maxResults' failed to satisfy \
                 constraint: Member must have value less than or equal to \
                 {MAX_RESULT_100_MAXIMUM}"
            ),
        ),
        (
            "far past the modelled maximum",
            MAX_RESULT_100_MAXIMUM * 10,
            format!("MaxResults cannot exceed {MAX_RESULT_100_MAXIMUM}"),
            format!(
                "1 validation error detected: Value at 'maxResults' failed to satisfy \
                 constraint: Member must have value less than or equal to \
                 {MAX_RESULT_100_MAXIMUM}"
            ),
        ),
    ];
    for (case, max_results, sentence, envelope) in refused {
        let query = format!("?maxResults={max_results}");

        let listed = list_executions(&connect, ABSENT_ID, &query).await;
        let actual = sentence_of(&listed.body);
        assert_eq!(
            listed.status, 400,
            "ListTestCaseExecutions, case {case:?}: expected HTTP 400, got {} {}",
            listed.status, listed.body
        );
        assert_eq!(
            listed.error_code, "InvalidParameterException",
            "ListTestCaseExecutions, case {case:?}: expected InvalidParameterException, got {:?}",
            listed.error_code
        );
        assert_eq!(
            actual, sentence,
            "ListTestCaseExecutions, case {case:?}: expected {sentence:?}, got {actual:?}"
        );

        let evaluated = evaluate_values(&connect, ABSENT_ID, &query).await;
        let actual = sentence_of(&evaluated.body);
        assert_eq!(
            evaluated.status, 400,
            "EvaluateDataTableValues, case {case:?}: expected HTTP 400, got {} {}",
            evaluated.status, evaluated.body
        );
        assert_eq!(
            evaluated.error_code, "InvalidRequestException",
            "EvaluateDataTableValues, case {case:?}: expected InvalidRequestException, got {:?}",
            evaluated.error_code
        );
        assert_eq!(
            actual, envelope,
            "EvaluateDataTableValues, case {case:?}: expected {envelope:?}, got {actual:?}"
        );
        for answer in [&listed, &evaluated] {
            assert!(
                !answer.body.to_string().contains(&max_results.to_string()),
                "case {case:?}: no refusal quotes the rejected value, got {}",
                answer.body
            );
        }
    }

    // A page size inside the bound is not refused at all: it reaches the instance lookup.
    let acted_on: Vec<(&str, i32)> = vec![
        ("the modelled minimum", MAX_RESULT_100_MINIMUM),
        ("a page size inside the bound", 25),
        ("the modelled maximum", MAX_RESULT_100_MAXIMUM),
    ];
    for (case, max_results) in acted_on {
        let query = format!("?maxResults={max_results}");
        for (operation, answer) in [
            (
                "ListTestCaseExecutions",
                list_executions(&connect, ABSENT_ID, &query).await,
            ),
            (
                "EvaluateDataTableValues",
                evaluate_values(&connect, ABSENT_ID, &query).await,
            ),
        ] {
            assert_eq!(
                answer.status, 404,
                "{operation}, case {case:?}: expected the lookup's HTTP 404, got {} {}",
                answer.status, answer.body
            );
        }
    }

    // The evaluation sets are judged the same way, and before the lookup: a request carrying
    // none is refused in that envelope naming the member and the bound it broke, while one
    // that carries no `Values` member at all is the body this service could not read.
    let empty_values = connect
        .send_answer(
            "POST",
            &format!("/data-tables/{ABSENT_ID}/{ABSENT_ID}/values/evaluate"),
            Some(json!({ "Values": [] })),
        )
        .await;
    let actual = sentence_of(&empty_values.body);
    let expected = "1 validation error detected: Value at 'values' failed to satisfy constraint: \
                    Member must have length greater than or equal to 1";
    assert_eq!(
        empty_values.status, 400,
        "no evaluation set: expected HTTP 400, got {} {}",
        empty_values.status, empty_values.body
    );
    assert_eq!(
        empty_values.error_code, "InvalidRequestException",
        "no evaluation set: expected InvalidRequestException, got {:?}",
        empty_values.error_code
    );
    assert_eq!(
        actual, expected,
        "no evaluation set: expected {expected:?}, got {actual:?}"
    );

    let absent_values = connect
        .send_answer(
            "POST",
            &format!("/data-tables/{ABSENT_ID}/{ABSENT_ID}/values/evaluate"),
            Some(json!({})),
        )
        .await;
    let actual = sentence_of(&absent_values.body);
    assert_eq!(
        absent_values.status, 400,
        "no Values member: expected HTTP 400, got {} {}",
        absent_values.status, absent_values.body
    );
    assert_eq!(
        absent_values.error_code, BODY_REJECTION_SHAPE,
        "no Values member: expected {BODY_REJECTION_SHAPE}, got {:?}",
        absent_values.error_code
    );
    assert_eq!(
        actual, "Invalid request body",
        "no Values member: expected the body-rejection sentence, got {actual:?}"
    );
    assert!(
        absent_values.body.get("__type").is_none(),
        "no Values member: the gateway's document names no shape in the body, got {}",
        absent_values.body
    );

    // A set that names no primary values is refused in the envelope too, pointing at the set's
    // own member by the position of that set in the list, counted from one.
    for (case, sets, position) in [
        ("the only set", json!([{ "AttributeNames": ["price"] }]), 1),
        (
            "the second of two sets",
            json!([
                { "AttributeNames": ["price"], "PrimaryValues": [{ "AttributeName": "sku", "Value": "a" }] },
                { "AttributeNames": ["price"] },
            ]),
            2,
        ),
    ] {
        let answer = connect
            .send_answer(
                "POST",
                &format!("/data-tables/{ABSENT_ID}/{ABSENT_ID}/values/evaluate"),
                Some(json!({ "Values": sets })),
            )
            .await;
        let actual = sentence_of(&answer.body);
        let expected = format!(
            "1 validation error detected: Value at 'values.{position}.member.primaryValues' \
             failed to satisfy constraint: Member must not be null"
        );
        assert_eq!(
            answer.status, 400,
            "case {case:?}: expected HTTP 400, got {} {}",
            answer.status, answer.body
        );
        assert_eq!(
            answer.error_code, "InvalidRequestException",
            "case {case:?}: expected InvalidRequestException, got {:?}",
            answer.error_code
        );
        assert_eq!(
            actual, expected,
            "case {case:?}: expected {expected:?}, got {actual:?}"
        );
    }
}

/// RULE (the listing reports its store): a resolved instance's listing is cut out of the
/// executions THAT INSTANCE holds, narrowed by every filter the request carries — so an
/// instance whose test-case plane recorded none reports an empty page, and one with records
/// reports exactly the ones the filters keep.
#[tokio::test]
async fn a_listing_reports_the_executions_its_instance_holds() {
    let connect = Connect::new();
    let (instance_id, _) = connect.create_instance(connect_managed("executions")).await;

    // An instance holding no execution: the page is empty, and the store said so.
    let empty = list_executions(&connect, &instance_id, "").await;
    assert_eq!(
        empty.status, 200,
        "an instance with no executions: expected HTTP 200, got {} {}",
        empty.status, empty.body
    );
    assert_eq!(
        empty.body["TestCaseExecutions"],
        json!([]),
        "an instance with no executions reports an empty page, got {}",
        empty.body
    );

    // Three executions of two test cases, in three statuses and at three instants.
    let epoch = SystemTime::UNIX_EPOCH;
    let seeded: Vec<(&str, &str, &str, &str, u64)> = vec![
        ("11111111-0000-4000-8000-000000000001", "case-a", "Checkout flow", "PASSED", 1_000),
        ("11111111-0000-4000-8000-000000000002", "case-a", "Checkout flow", "PROCESSING", 2_000),
        ("11111111-0000-4000-8000-000000000003", "case-b", "Callback flow", "FAILED", 3_000),
    ];
    {
        let state = connect_state::service_state(connect.engine())
            .expect("the shared in-memory engine carries this service's store");
        let mut store = state.lock();
        let instance = store
            .instances
            .get_mut(&instance_id)
            .expect("the instance this suite created");
        for (id, test_case_id, test_case_name, status, started_at_ms) in &seeded {
            instance.test_case_executions.insert(
                (*id).to_string(),
                TestCaseExecutionRecord {
                    id: (*id).to_string(),
                    test_case_id: (*test_case_id).to_string(),
                    test_case_name: (*test_case_name).to_string(),
                    status: (*status).to_string(),
                    started_at: epoch + Duration::from_millis(*started_at_ms),
                    ended_at: None,
                    tags: BTreeMap::new(),
                },
            );
        }
    }

    let all: Vec<&str> = seeded.iter().map(|row| row.0).collect();
    let cases: Vec<(&str, String, Vec<&str>)> = vec![
        ("no filter", String::new(), all.clone()),
        (
            "a status one execution is in",
            "?status=PROCESSING".to_string(),
            vec![seeded[1].0],
        ),
        (
            "a status no execution is in",
            "?status=STOPPED".to_string(),
            Vec::new(),
        ),
        (
            "the test case two executions ran",
            "?testCaseId=case-a".to_string(),
            vec![seeded[0].0, seeded[1].0],
        ),
        (
            "the name of the other test case",
            "?testCaseName=Callback%20flow".to_string(),
            vec![seeded[2].0],
        ),
        (
            "executions started after the first",
            "?startTime=1500".to_string(),
            vec![seeded[1].0, seeded[2].0],
        ),
        (
            "executions started before the last",
            "?endTime=2500".to_string(),
            vec![seeded[0].0, seeded[1].0],
        ),
        (
            "a window around the middle one",
            "?startTime=1500&endTime=2500".to_string(),
            vec![seeded[1].0],
        ),
        (
            "two filters that keep nothing together",
            "?status=PASSED&testCaseId=case-b".to_string(),
            Vec::new(),
        ),
    ];
    for (case, query, expected) in cases {
        let answer = list_executions(&connect, &instance_id, &query).await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: expected HTTP 200, got {} {}",
            answer.status, answer.body
        );
        let actual = execution_ids(&answer.body);
        assert_eq!(
            actual, expected,
            "case {case:?}: expected {expected:?}, got {actual:?}"
        );
    }

    // The page size the request asks for bounds the page, and the token walks the rest.
    let first = list_executions(&connect, &instance_id, "?maxResults=2").await;
    assert_eq!(
        execution_ids(&first.body),
        vec![seeded[0].0, seeded[1].0],
        "the first page holds the first two executions, got {}",
        first.body
    );
    let token = first.body["NextToken"]
        .as_str()
        .unwrap_or_else(|| panic!("a truncated page carries a NextToken, got {}", first.body))
        .to_string();
    let second = list_executions(
        &connect,
        &instance_id,
        &format!("?maxResults=2&nextToken={token}"),
    )
    .await;
    assert_eq!(
        execution_ids(&second.body),
        vec![seeded[2].0],
        "the second page holds the rest, got {}",
        second.body
    );
    assert_eq!(
        second.body["NextToken"],
        Value::Null,
        "the last page carries no token, got {}",
        second.body
    );

    // The listing reported the records; it did not consume them.
    let again = list_executions(&connect, &instance_id, "").await;
    assert_eq!(
        execution_ids(&again.body),
        all,
        "reading the listing changes nothing a later caller sees, got {}",
        again.body
    );
}

/// The `TestCaseExecutionId`s a listing reported, in the order it reported them.
fn execution_ids(body: &Value) -> Vec<&str> {
    body["TestCaseExecutions"]
        .as_array()
        .unwrap_or_else(|| panic!("a listing reports an execution list, got {body}"))
        .iter()
        .map(|entry| {
            entry["TestCaseExecutionId"]
                .as_str()
                .unwrap_or_else(|| panic!("an execution reports its id, got {entry}"))
        })
        .collect()
}

/// RULE (the member the text travels in): the test-case and data-table operations report the
/// text of a failure under the lowercase `message` key and no other, while the contact
/// operations beside them report it under `Message` — so a client reading either operation's
/// refusal finds the sentence where that operation's wire puts it.
#[tokio::test]
async fn the_failure_text_travels_in_the_member_the_operation_carries_it_in() {
    let connect = Connect::new();
    let (instance_id, contact_id) = instance_with_a_chat(&connect, "wire-member").await;

    let lowercase: Vec<(&str, Answer)> = vec![
        (
            "ListTestCaseExecutions, an absent instance",
            list_executions(&connect, ABSENT_ID, "").await,
        ),
        (
            "ListTestCaseExecutions, a refused status",
            list_executions(&connect, ABSENT_ID, "?status=FINISHED").await,
        ),
        (
            "EvaluateDataTableValues, an absent instance",
            evaluate_values(&connect, ABSENT_ID, "").await,
        ),
        (
            "EvaluateDataTableValues, a table the instance does not hold",
            evaluate_values(&connect, &instance_id, "").await,
        ),
        (
            "EvaluateDataTableValues, a page size below the bound",
            evaluate_values(&connect, ABSENT_ID, "?maxResults=0").await,
        ),
    ];
    for (case, answer) in lowercase {
        assert!(
            answer.status >= 400,
            "case {case:?}: this row has to be a failure, got {} {}",
            answer.status,
            answer.body
        );
        assert!(
            answer.body.get("message").and_then(Value::as_str).is_some(),
            "case {case:?}: the text travels under `message`, got {}",
            answer.body
        );
        assert!(
            answer.body.get("Message").is_none(),
            "case {case:?}: and under that key alone, got {}",
            answer.body
        );
    }

    let capitalised: Vec<(&str, Answer)> = vec![
        (
            "StopContactMediaProcessing, an absent contact",
            stop_media_processing(&connect, &instance_id, ABSENT_ID).await,
        ),
        (
            "StopContactMediaProcessing, an absent instance",
            stop_media_processing(&connect, ABSENT_ID, &contact_id).await,
        ),
    ];
    for (case, answer) in capitalised {
        assert_eq!(
            answer.status, 404,
            "case {case:?}: expected HTTP 404, got {} {}",
            answer.status, answer.body
        );
        assert!(
            answer.body.get("Message").and_then(Value::as_str).is_some(),
            "case {case:?}: the text travels under `Message`, got {}",
            answer.body
        );
        assert!(
            answer.body.get("message").is_none(),
            "case {case:?}: and under that key alone, got {}",
            answer.body
        );
    }
}
