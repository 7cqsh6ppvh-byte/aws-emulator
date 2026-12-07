// SPDX-License-Identifier: CC0-1.0

//! What `GetOriginAccessControlConfig` answers an `Id` it cannot resolve, end to end over HTTP.
//!
//! The rule under test: HOW MUCH of a path identifier an operation reads before it resolves it
//! against the store is that ROUTE's own contract, and the origin access control's CONFIGURATION
//! DOCUMENT read reads NOTHING of it: `Id` is a required `@httpLabel` on a plain `string` with no
//! `@pattern` and no `@length`, and `AccessDenied` (403) and `NoSuchOriginAccessControl` (404)
//! are the only errors the route models
//! (`smithy_query(query="operation",operation="GetOriginAccessControlConfig")`), so every value
//! is carried through to the STORE however it is written and each one the account holds no
//! control under is the control reported ABSENT — HTTP 404, `NoSuchOriginAccessControl` and "The
//! specified origin access control does not exist." The route never reports a value it cannot
//! read, which is a refusal of the caller's own identifier handling and tells a caller the
//! request can never succeed as written.
//!
//! The rows span what the rule generalises over — the FORM of the submitted value: its alphabet
//! (the digits and uppercase letters an identifier is minted in, lower case, hex), its namespace
//! letter (the one this kind is minted under, another kind's, one no kind of this service mints,
//! none at all), its width (one character, one short of the issued width, the issued width, far
//! wider than CloudFront issues), its separators (none, a hyphen, an underscore, a dot, the
//! 8-4-4-4-12 grouping of a UUID), and what it NAMES: a control's own name, and the identifier
//! of a control a delete retired. The sentence is fixed text, so every row also asserts the
//! answer echoes nothing of the value submitted.
//!
//! The per-route split stands beside it: the route addressed by the CONTROL itself
//! (`GET /2020-05-31/origin-access-control/{Id}`) does read the submitted value's form, so a
//! value written outside the identifier alphabet earns the identifier IT cannot read while the
//! configuration read reports the control that is absent. The values this account really holds a
//! record of ANOTHER kind under are the same split over the records rather than the form, and
//! `origin_access_control_identifier_resolves_against_the_store` drives those through both
//! routes.
//!
//! The positive control: the control this account really holds is read back through
//! `GetOriginAccessControlConfig` after every refusal, reporting the `Name`, the
//! `SigningProtocol`, the `SigningBehavior` and the `OriginAccessControlOriginType` its create
//! submitted.
//!
//! The wire harness, the configuration table and the create helpers are the crate's own
//! (`distribution_lifecycle`, `origin_access_control_lifecycle`).

use smithy_server_runtime::MultiServiceRouter;

use crate::distribution_lifecycle::{call, emulator, Answer, API_VERSION};
use crate::origin_access_control_lifecycle::{create_control, get_control, table, Control};

/// The one sentence this route states "the account holds no control under this id" in, written
/// out here rather than read off the crate under test: the WORDING is what this suite holds it
/// to.
const NO_SUCH_CONTROL: &str = "The specified origin access control does not exist.";

/// The sentence the route addressed by the CONTROL answers a value it cannot read — the answer
/// this suite pins to that route and to no value of the configuration read.
const UNREADABLE_IDENTIFIER: &str = "Id format is invalid";

/// The code both routes answer an `Id` they cannot resolve under.
const NO_SUCH_CONTROL_CODE: &str = "NoSuchOriginAccessControl";

/// The `Name` the control this suite reads back was created with.
const LIVE_CONTROL_NAME: &str = "oac-config-read-no-form";

/// `GET /2020-05-31/origin-access-control/{Id}/config` — the operation's own `http` binding.
async fn read_config(router: &MultiServiceRouter, id: &str) -> Answer {
    call(
        router,
        "GET",
        &format!("/{API_VERSION}/origin-access-control/{id}/config"),
        None,
        None,
    )
    .await
}

/// Create one control from the crate's own configuration table and report the configuration it
/// was created from, its identifier and the version token the create handed back.
async fn create_one(
    router: &MultiServiceRouter,
    row: usize,
    case: &str,
    name: &str,
) -> (Control, String, String) {
    let control = table()[row].with_name(case, name);
    let created = create_control(router, &control.xml()).await;
    assert_eq!(
        created.status, 201,
        "case {case}: expected HTTP 201 from CreateOriginAccessControl, got {} with {}",
        created.status, created.raw
    );
    let id = created.root().text_at("Id").unwrap_or_default().to_string();
    let etag = created.header("etag").to_string();
    (control, id, etag)
}

/// Assert one refusal: the status, the code, the exact sentence, and that nothing of the
/// submitted value reached the wire.
fn assert_refused(answer: &Answer, case: &str, id: &str, expected: &str) {
    assert_eq!(
        answer.status, 404,
        "case {case}: expected HTTP 404, got {} with {}",
        answer.status, answer.raw
    );
    assert_eq!(
        answer.error_code(),
        NO_SUCH_CONTROL_CODE,
        "case {case}: expected {NO_SUCH_CONTROL_CODE}, got {:?} with {}",
        answer.error_code(),
        answer.raw
    );
    let message = answer.root().find_text("Message").unwrap_or_default();
    assert_eq!(
        message, expected,
        "case {case}: expected the sentence {expected:?}, got {message:?}"
    );
    if id.len() >= 8 {
        assert!(
            !answer.raw.contains(id),
            "case {case}: the refusal echoed {id:?} back in {}",
            answer.raw
        );
    }
}

/// Assert the control this account holds is still served by the configuration read at its own
/// identifier, reporting the configuration its create submitted.
async fn assert_reads_back(
    router: &MultiServiceRouter,
    id: &str,
    expected: &Control,
    context: &str,
) {
    let read = read_config(router, id).await;
    assert_eq!(
        read.status, 200,
        "case {context}: expected HTTP 200 from GetOriginAccessControlConfig, got {} with {}",
        read.status, read.raw
    );
    let served = read.root();
    assert_eq!(
        served.name(),
        "OriginAccessControlConfig",
        "case {context}: expected the configuration as the payload, got {}",
        read.raw
    );
    expected.assert_matches(served, context, &read.raw);
}

/// Whether `value` is written in the characters CloudFront writes an entity identifier in:
/// decimal digits and uppercase ASCII letters, and nothing else — which is what the route
/// addressed by the CONTROL reads, and what this route does not.
fn in_the_identifier_alphabet(value: &str) -> bool {
    !value.is_empty()
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || byte.is_ascii_uppercase())
}

/// Every value this suite submits in place of an identifier the account holds a control under,
/// each a (case, id) pair, varying the alphabet, the namespace letter, the width, the separators
/// and what the value NAMES. `minted` is an identifier this account really holds, so the rows can
/// vary a real one; `retired` is the identifier of a control a delete has retired.
fn names_no_control(minted: &str, retired: &str) -> Vec<(String, String)> {
    let body = &minted[1..];
    let mut one_short = minted.to_string();
    one_short.pop();

    vec![
        // The alphabet and width an identifier is minted in, under the letter this kind shares
        // with the distributions, the streaming distributions and the origin access identities.
        (
            "an unissued identifier under the shared namespace letter".to_string(),
            format!("E{}", "0".repeat(body.len())),
        ),
        (
            "another kind's namespace letter at the issued width".to_string(),
            format!("K{body}"),
        ),
        (
            "a namespace letter no kind of this service mints".to_string(),
            format!("W{body}"),
        ),
        // Widths CloudFront issues no identifier at.
        ("a single character".to_string(), "E".to_string()),
        ("a body one character short".to_string(), one_short),
        (
            "a body far wider than any identifier this service issues".to_string(),
            format!("E{}", "A".repeat(200)),
        ),
        (
            "a run of digits under no namespace letter".to_string(),
            "0123456789012".to_string(),
        ),
        // Alphabets no identifier of this mint is written in.
        (
            "a minted identifier in lower case".to_string(),
            minted.to_lowercase(),
        ),
        (
            "a hexadecimal token in lower case".to_string(),
            "deadbeefcafe01".to_string(),
        ),
        // Separators no minted identifier carries.
        (
            "a hyphenated lower-case token a caller made up".to_string(),
            "nonexistent-origin-access-control".to_string(),
        ),
        (
            "a token around an underscore".to_string(),
            "oac_absent_control".to_string(),
        ),
        (
            "a UUID, the namespace the policy kinds are keyed by".to_string(),
            "3f2504e0-4f89-11d3-9a0c-0305e82c3301".to_string(),
        ),
        (
            "a domain name rather than an identifier".to_string(),
            "d111111abcdef8.cloudfront.net".to_string(),
        ),
        ("a bare word".to_string(), "nonexistent".to_string()),
        // Values that name something, but never a control this account holds.
        (
            "the live control's name rather than its identifier".to_string(),
            LIVE_CONTROL_NAME.to_string(),
        ),
        (
            "the identifier of a control a delete retired".to_string(),
            retired.to_string(),
        ),
    ]
}

/// Stand up the control this suite reads back and a second control a delete retires, and report
/// `(the configuration, its id, the retired id)`.
async fn live(router: &MultiServiceRouter) -> (Control, String, String) {
    let (control, id, _) = create_one(
        router,
        0,
        "the control this suite reads back",
        LIVE_CONTROL_NAME,
    )
    .await;
    let (_, retired_id, retired_etag) = create_one(
        router,
        1,
        "the control this suite retires",
        "oac-config-read-no-form-retired",
    )
    .await;
    let deleted = call(
        router,
        "DELETE",
        &format!("/{API_VERSION}/origin-access-control/{retired_id}"),
        None,
        Some(&retired_etag),
    )
    .await;
    assert_eq!(
        deleted.status, 204,
        "case retiring a control: expected HTTP 204 from DeleteOriginAccessControl, got {} with \
         {}",
        deleted.status, deleted.raw
    );
    (control, id, retired_id)
}

/// RULE: `GetOriginAccessControlConfig` reads nothing of the way a submitted `Id` is written —
/// it carries every value through to the store — so each one the account holds no control under
/// is the control reported ABSENT, under the one sentence that condition is stated in, whatever
/// alphabet, namespace letter, width or separator the value carries.
#[tokio::test]
async fn every_identifier_the_config_read_cannot_resolve_is_the_absent_control() {
    let router = emulator();
    let (control, id, retired) = live(&router).await;

    let rows = names_no_control(&id, &retired);
    // The table must carry values the control's own route would tell apart, or it could not
    // show that THIS route reads no form.
    assert!(
        rows.iter().any(|(_, row)| in_the_identifier_alphabet(row))
            && rows.iter().any(|(_, row)| !in_the_identifier_alphabet(row)),
        "the table must carry values written inside the identifier alphabet and outside it, \
         got {rows:?}"
    );

    for (case, candidate) in &rows {
        let answer = read_config(&router, candidate).await;
        assert_refused(
            &answer,
            &format!("GetOriginAccessControlConfig with {case} ({candidate:?})"),
            candidate,
            NO_SUCH_CONTROL,
        );
    }

    // Reporting absence wrote nothing: the control this account holds is served at its own
    // identifier, with the configuration its create submitted.
    assert_reads_back(&router, &id, &control, "after every refusal").await;
}

/// RULE, as the per-route split: the route addressed by the CONTROL itself does read the
/// submitted value's form, so the rows the configuration read reports absent earn the identifier
/// IT cannot read wherever they were never an identifier of this service — the same code and
/// status, two conditions, decided per route rather than by one shared reading.
#[tokio::test]
async fn the_controls_own_read_still_reads_the_identifier_form() {
    let router = emulator();
    let (control, id, retired) = live(&router).await;

    for (case, candidate) in names_no_control(&id, &retired) {
        // The control's own read: a value of the identifier alphabet that names no control is
        // the control reported absent, and a value written outside it is the identifier that
        // route reports it cannot read.
        let expected = if in_the_identifier_alphabet(&candidate) {
            NO_SUCH_CONTROL
        } else {
            UNREADABLE_IDENTIFIER
        };
        let own = get_control(&router, &candidate).await;
        assert_refused(
            &own,
            &format!("GetOriginAccessControl with {case} ({candidate:?})"),
            &candidate,
            expected,
        );

        // The same value on the configuration document read, which reads no form at all.
        let config_read = read_config(&router, &candidate).await;
        assert_refused(
            &config_read,
            &format!("GetOriginAccessControlConfig with {case} ({candidate:?})"),
            &candidate,
            NO_SUCH_CONTROL,
        );
    }

    assert_reads_back(&router, &id, &control, "after every refusal").await;
}

/// RULE, as the reporting call it is: the configuration read writes nothing, so the same `Id`
/// earns the same answer however often it is asked for — and an identifier that names a control
/// until a delete retires it earns the served configuration first and the absent sentence after,
/// the STORE being the whole of what decides.
#[tokio::test]
async fn reporting_an_absent_control_leaves_the_next_caller_the_same_answer() {
    let router = emulator();
    let (control, id, _) = create_one(
        &router,
        0,
        "the control this test retires",
        "oac-config-read-no-form-repeat",
    )
    .await;

    // One value written outside the identifier alphabet and one written inside it: this route
    // answers both the same way, and answering changes nothing for the next caller.
    for (case, candidate) in [
        (
            "a hyphenated lower-case token a caller made up",
            "nonexistent-origin-access-control".to_string(),
        ),
        (
            "an unissued identifier of the shared mint",
            format!("E{}", "0".repeat(id.len() - 1)),
        ),
    ] {
        for attempt in 1..=3 {
            let answer = read_config(&router, &candidate).await;
            assert_refused(
                &answer,
                &format!(
                    "GetOriginAccessControlConfig attempt {attempt} with {case} ({candidate:?})"
                ),
                &candidate,
                NO_SUCH_CONTROL,
            );
        }
    }

    assert_reads_back(&router, &id, &control, "before the delete").await;
    let etag = get_control(&router, &id).await.header("etag").to_string();
    let deleted = call(
        &router,
        "DELETE",
        &format!("/{API_VERSION}/origin-access-control/{id}"),
        None,
        Some(&etag),
    )
    .await;
    assert_eq!(
        deleted.status, 204,
        "case deleting the live control: expected HTTP 204, got {} with {}",
        deleted.status, deleted.raw
    );

    for attempt in 1..=2 {
        let answer = read_config(&router, &id).await;
        assert_refused(
            &answer,
            &format!("GetOriginAccessControlConfig attempt {attempt} after the delete"),
            &id,
            NO_SUCH_CONTROL,
        );
    }
}
