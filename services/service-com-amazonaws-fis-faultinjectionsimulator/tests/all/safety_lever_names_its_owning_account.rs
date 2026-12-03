// SPDX-License-Identifier: CC0-1.0

//! RULE: a reported safety lever NAMES the account that owns it, and the account it names is
//! the account its own ARN is minted under — one account number, carried by both members
//! that name an account, whichever operation reports the lever, whatever Region the request
//! is signed for, whatever state the lever is held in and however often it is reported.
//!
//! This suite pins the AGREEMENT between the two members that name an account, rather than
//! each member's value on its own: the account is read back out of the lever's ARN (the
//! `account` field of an ARN, its fifth colon-separated field) and compared with the lever's
//! own account member, so a report that drops the member, fills it with something that is
//! not written as an account number, or names a different account than it minted the ARN
//! under fails here. Its sibling `tests/all/safety_lever_report_matches_the_model.rs` pins
//! the declared MEMBER LIST of a reported lever and each member's expected value; this one
//! pins the relation between them, which no single expected value can state.
//!
//! The reports it is asserted over differ along everything the rule generalises over: the
//! operation reporting the lever (`GetSafetyLever` and `UpdateSafetyLeverState`), the Region
//! the call is signed for, the state the lever is in (untouched, an engage still taking
//! effect, settled `engaged`, taken back to `disengaged`), whether the update CHANGED
//! anything (a no-op disengage of a lever that already holds nothing changes nothing and is
//! still a report), and repeated reads of one unchanged lever.
//!
//! The HTTP harness below is local to this suite, as each sibling suite's is.

use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_fis_faultinjectionsimulator::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The id the account's own safety lever is named by.
const LEVER_ID: &str = "default";

/// How many decimal digits an AWS account number is written with — what the account field of
/// an ARN and a reported account member both carry.
const ACCOUNT_ID_DIGITS: usize = 12;

/// The account this emulator serves, which every ARN it mints carries
/// (`::engine::EMULATOR_ACCOUNT_ID`) and therefore the account the one lever it reports
/// belongs to: FIS gives an account exactly one lever and publishes no API that creates or
/// enumerates one. Spelled out so a changed account fails here.
const ACCOUNT_ID: &str = "000000000000";

/// How long a case keeps looking for the transition the clock owes an engaged lever before
/// giving up. Generous: the emulator's span is non-zero and well under this, and each case
/// waits for the CONDITION rather than for a time.
const POLL_BUDGET: Duration = Duration::from_secs(30);

/// How long to wait between two looks at a lever whose transition is still due.
const POLL_PAUSE: Duration = Duration::from_millis(25);

/// A SigV4 credential scope naming this service, for `region`. The service field is what
/// routes the request to fis; the region field is what a minted ARN names.
fn signed_for(region: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{region}/fis/aws4_request, \
         SignedHeaders=host, Signature=abc"
    )
}

/// One emulator: a router carrying only this service, over one shared engine.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(engine));
    router
}

/// What the emulator answered: the HTTP status and the JSON body.
struct Answer {
    status: u16,
    body: Value,
}

async fn send(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    body: Option<Value>,
    region: &str,
) -> Answer {
    let payload = body
        .map(|value| Bytes::from(serde_json::to_vec(&value).expect("the test body serializes")))
        .unwrap_or_default();
    let request = ::http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", "fis.us-east-1.amazonaws.com")
        .header("authorization", signed_for(region))
        .header("content-type", "application/json")
        .body(payload)
        .expect("the test request is well formed");

    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let bytes = response.into_body();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or_else(|error| {
            panic!(
                "{method} {uri} answered a body that is not JSON ({error}): {:?}",
                String::from_utf8_lossy(&bytes)
            )
        })
    };
    Answer { status, body }
}

/// `GetSafetyLever`: report the account's lever.
async fn get_lever(router: &MultiServiceRouter, region: &str) -> Answer {
    send(
        router,
        "GET",
        &format!("/safetyLevers/{LEVER_ID}"),
        None,
        region,
    )
    .await
}

/// `UpdateSafetyLeverState`: ask the lever for `status`, giving `reason` for it.
async fn update_lever(
    router: &MultiServiceRouter,
    status: &str,
    reason: &str,
    region: &str,
) -> Answer {
    send(
        router,
        "PATCH",
        &format!("/safetyLevers/{LEVER_ID}/state"),
        Some(json!({ "state": { "status": status, "reason": reason } })),
        region,
    )
    .await
}

/// The account field of an ARN: its fifth colon-separated field
/// (`arn:partition:service:region:account:resource`).
fn account_of_arn(case: &str, arn: &str) -> String {
    let field = arn.split(':').nth(4).unwrap_or_else(|| {
        panic!("case {case:?}: expected an ARN with an account field, got {arn:?}")
    });
    field.to_string()
}

/// The account one report of the lever names, asserted to satisfy the rule: the report is a
/// 200 carrying a lever, the lever names an account written as an account number, and that
/// account is the one its ARN was minted under.
fn owning_account_named_by(case: &str, answer: &Answer) -> String {
    assert_eq!(
        answer.status, 200,
        "case {case:?}: expected HTTP 200 carrying a lever, got {} with {:?}",
        answer.status, answer.body
    );

    let lever = &answer.body["safetyLever"];
    let reported = lever["accountId"].as_str().unwrap_or_else(|| {
        panic!(
            "case {case:?}: expected the lever to name the account it belongs to, got {lever:?}"
        )
    });
    assert!(
        reported.len() == ACCOUNT_ID_DIGITS && reported.bytes().all(|byte| byte.is_ascii_digit()),
        "case {case:?}: expected an account written as a {ACCOUNT_ID_DIGITS}-digit account \
         number, got {reported:?}"
    );

    let arn = lever["arn"].as_str().unwrap_or_else(|| {
        panic!("case {case:?}: expected the lever to carry its ARN, got {lever:?}")
    });
    let minted_under = account_of_arn(case, arn);
    assert_eq!(
        reported, minted_under,
        "case {case:?}: expected the account the lever names to be the account its ARN is \
         minted under ({minted_under:?}), got {reported:?} with {lever:?}"
    );

    reported.to_string()
}

/// Read the lever until it reports `wanted`, or [`POLL_BUDGET`] runs out; every read on the
/// way is one more report the rule has to hold for. Returns the accounts those reads named.
async fn poll_until_status(
    router: &MultiServiceRouter,
    case: &str,
    region: &str,
    wanted: &str,
) -> Vec<String> {
    let deadline = std::time::Instant::now() + POLL_BUDGET;
    let mut named = Vec::new();
    loop {
        let answer = get_lever(router, region).await;
        named.push(owning_account_named_by(case, &answer));
        let status = answer.body["safetyLever"]["state"]["status"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        if status == wanted {
            return named;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "case {case:?}: the lever never reported {wanted:?}, last report {:?}",
            answer.body
        );
        tokio::time::sleep(POLL_PAUSE).await;
    }
}

#[tokio::test]
async fn every_report_of_the_lever_names_the_account_its_arn_is_minted_under() {
    // The rows differ along the Region the calls are signed for, which is the only thing
    // about the lever's ARN that changes between them.
    for region in ["us-east-1", "eu-central-1", "ap-southeast-4", "sa-east-1"] {
        let router = emulator();
        let mut named: Vec<(String, String)> = Vec::new();

        // An untouched lever, reported by the read path.
        let case = format!("{region}: an untouched lever, read");
        let answer = get_lever(&router, region).await;
        named.push((case.clone(), owning_account_named_by(&case, &answer)));

        // The same lever read again: a report does not stop naming its account because it
        // was read once already.
        let case = format!("{region}: the untouched lever, read again");
        let answer = get_lever(&router, region).await;
        named.push((case.clone(), owning_account_named_by(&case, &answer)));

        // A no-op update: the lever already holds nothing, so a disengage changes nothing
        // and is still a report of the lever on the WRITE path.
        let case = format!("{region}: a no-op disengage, which changes nothing");
        let answer = update_lever(&router, "disengaged", "nothing to release", region).await;
        named.push((case.clone(), owning_account_named_by(&case, &answer)));

        // An engage, whose effect is still taking hold when it answers.
        let case = format!("{region}: an engage still taking effect");
        let answer = update_lever(&router, "engaged", "holding the account", region).await;
        named.push((case.clone(), owning_account_named_by(&case, &answer)));

        // Every read while that engage settles, and the settled report itself.
        let case = format!("{region}: the engage settling, polled");
        for account in poll_until_status(&router, &case, region, "engaged").await {
            named.push((case.clone(), account));
        }

        // The lever taken back to disengaged, reported by the write path and then the read
        // path.
        let case = format!("{region}: a disengage of a holding lever");
        let answer = update_lever(&router, "disengaged", "released again", region).await;
        named.push((case.clone(), owning_account_named_by(&case, &answer)));

        let case = format!("{region}: the released lever, read back");
        let answer = get_lever(&router, region).await;
        named.push((case.clone(), owning_account_named_by(&case, &answer)));

        for (case, account) in &named {
            assert_eq!(
                account, ACCOUNT_ID,
                "case {case:?}: expected every report to name the account the lever belongs \
                 to ({ACCOUNT_ID:?}), got {account:?}"
            );
        }
    }
}
