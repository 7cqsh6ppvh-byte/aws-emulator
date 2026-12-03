// SPDX-License-Identifier: CC0-1.0

//! The LETTER CASE of the endpoint authority a request states, and the account its
//! `{AccountId}.` host prefix names there.
//!
//! RULE: a client builds the host it sends to by prepending the modelled
//! `{AccountId}.` prefix to whatever endpoint authority it resolved, and that
//! authority is read the way a host is COMPARED — case-insensitively, the host
//! subcomponent of a URI being case-insensitive — so the label ahead of THIS
//! service's own published endpoint is the account the request names in every
//! letter case the client may have written the endpoint in, whatever that label
//! reads as. An account the caller holds no credentials for is then refused
//! before the request is carried out, in the one answer this service gives such a
//! request ([`crate::access_point_lifecycle::assert_foreign_account_refused`]),
//! and the caller's own account is served.
//!
//! Why the letter case decides anything at all: the leading label of an authority
//! this service does NOT publish is the account only when it is shaped the way
//! the `AccountId` host label is (`@pattern ^\d{12}$`) — that shape is the only
//! thing telling a prefixed account from the first label of the host itself —
//! while ahead of this service's own endpoint the label is the account whatever
//! text it carries. So a label that is no account id at all is read as one only
//! when the authority behind it is recognized as this service's endpoint, and a
//! client that wrote that endpoint in capitals must be read exactly like one that
//! wrote it in lower case.
//!
//! The rows differ along what the rule generalises over: the letter case the
//! authority is written in (as published, upper, mixed, and capitalised label by
//! label), the account the prefix names (the caller's own, another account, text
//! that is no account id, and ids one digit short of and one past the pattern),
//! and — as the contrast that keeps the rule honest — the same labels ahead of an
//! authority this service does not publish, where only an account-shaped label is
//! a prefix at all.

use crate::access_point_lifecycle::{
    assert_foreign_account_refused, Emulator, Reply, ACCOUNT, OTHER_ACCOUNT, REGION, XMLNS,
};
use crate::account_authorization::send_to;

/// The access point every row reads, and the bucket it fronts.
const ACCESS_POINT: &str = "letter-case-ap";
const BUCKET: &str = "reports";

/// The one call every row makes: a read of that access point, which is served for
/// the caller's own account and refused for any other.
fn read_uri() -> String {
    format!("/v20180820/accesspoint/{ACCESS_POINT}")
}

/// One way a client may have written this service's own endpoint: the case of the
/// row, and the authority with the account prefix left to the row to prepend.
struct Endpoint {
    case: &'static str,
    /// The endpoint authority itself, as the client wrote it.
    authority: String,
    /// Whether this is an authority this service PUBLISHES, where the label ahead
    /// of it is the account whatever it reads as. For an authority it does not
    /// publish only an account-shaped label is a prefix.
    published: bool,
}

/// Every spelling of the endpoint the rows are run over: this service's own
/// endpoint in four letter cases, and two authorities it does not publish (the
/// loopback address a client of this emulator is configured with, and a named
/// host) as the contrast.
fn endpoints() -> Vec<Endpoint> {
    vec![
        Endpoint {
            case: "this service's endpoint as it is published",
            authority: format!("s3-control.{REGION}.amazonaws.com"),
            published: true,
        },
        Endpoint {
            case: "this service's endpoint in capitals",
            authority: format!("s3-control.{REGION}.amazonaws.com").to_uppercase(),
            published: true,
        },
        Endpoint {
            case: "this service's endpoint with each label capitalised",
            authority: format!("S3-Control.{REGION}.AmazonAWS.Com"),
            published: true,
        },
        Endpoint {
            case: "this service's endpoint written in mixed case",
            authority: format!("s3-CONTROL.{REGION}.amazonAWS.com"),
            published: true,
        },
        Endpoint {
            case: "a loopback authority this emulator is reached on",
            authority: "127.0.0.1:9297".to_string(),
            published: false,
        },
        Endpoint {
            case: "a named host a client was configured with",
            authority: "emulator.test:9297".to_string(),
            published: false,
        },
    ]
}

/// One account a host prefix may name: the case, the label, and whether that
/// label is shaped the way the `AccountId` host label is (`^\d{12}$`), which is
/// what makes it a prefix ahead of an authority this service does not publish.
struct Prefixed {
    case: &'static str,
    account: String,
    account_shaped: bool,
}

/// The accounts the rows prepend: the caller's own, another account, text that is
/// no account id at all, and ids one digit short of and one past the pattern.
fn prefixes() -> Vec<Prefixed> {
    vec![
        Prefixed {
            case: "the caller's own account",
            account: ACCOUNT.to_string(),
            account_shaped: true,
        },
        Prefixed {
            case: "another account",
            account: OTHER_ACCOUNT.to_string(),
            account_shaped: true,
        },
        Prefixed {
            case: "text that is no account id",
            account: "notanaccountid".to_string(),
            account_shaped: false,
        },
        Prefixed {
            case: "one digit short of the pattern",
            account: "12345678901".to_string(),
            account_shaped: false,
        },
        Prefixed {
            case: "one digit past the pattern",
            account: "1234567890123".to_string(),
            account_shaped: false,
        },
    ]
}

/// An emulator holding the access point every row reads.
async fn emulator_holding_the_access_point() -> Emulator {
    let emulator = Emulator::start();
    emulator.provision_bucket(ACCESS_POINT, BUCKET);
    let created = emulator
        .call(
            "PUT",
            &read_uri(),
            ACCOUNT,
            &format!(
                "<CreateAccessPointRequest xmlns=\"{XMLNS}\"><Bucket>{BUCKET}</Bucket>\
                 </CreateAccessPointRequest>"
            ),
        )
        .await;
    assert_eq!(
        created.status, 200,
        "setup: the access point every row reads must be created, got {} with body {}",
        created.status, created.body
    );
    emulator
}

/// Assert `reply` is the read SERVED: the access point this emulator holds,
/// reported to the caller it belongs to.
fn assert_served(case: &str, reply: &Reply) {
    assert_eq!(
        (reply.status, reply.text("Name").as_deref()),
        (200, Some(ACCESS_POINT)),
        "case {case:?}: expected the read to be served 200 reporting {ACCESS_POINT:?}, got {} \
         with body {}",
        reply.status,
        reply.body
    );
}

/// The rule, over every letter case of the endpoint and every account a prefix may
/// name, with the `x-amz-account-id` header naming the CALLER'S OWN account in
/// every row — so what each row grades is the account read off the host.
#[tokio::test]
async fn the_account_a_host_prefix_names_is_read_in_every_letter_case_of_this_endpoint() {
    let emulator = emulator_holding_the_access_point().await;

    for endpoint in endpoints() {
        for prefixed in prefixes() {
            let case = format!("{} ahead of {}", prefixed.case, endpoint.case);
            let authority = format!("{}.{}", prefixed.account, endpoint.authority);
            let reply = send_to(
                &emulator,
                &authority,
                Some(ACCOUNT),
                "GET",
                &read_uri(),
                "",
            )
            .await;
            // The label is the account the request names when it sits ahead of
            // this service's own endpoint, whatever it reads as, and ahead of any
            // other authority only when it is shaped the way that host label is.
            let names_the_account = endpoint.published || prefixed.account_shaped;
            match names_the_account && prefixed.account != ACCOUNT {
                true => assert_foreign_account_refused(&case, &prefixed.account, &reply),
                false => assert_served(&case, &reply),
            }
        }
    }
}

/// The other half of the rule: the account read off the host decides on its own,
/// so a request whose HEADER names the caller's own account is still refused for
/// the account its host prefix names — and nothing of the access point is
/// reported beside that refusal, the account being authorized ahead of any read.
#[tokio::test]
async fn a_capitalised_endpoint_leaks_nothing_for_an_account_its_prefix_names() {
    let emulator = emulator_holding_the_access_point().await;
    let endpoint = format!("s3-control.{REGION}.amazonaws.com").to_uppercase();

    for prefixed in prefixes() {
        if prefixed.account == ACCOUNT {
            continue;
        }
        let case = format!("{} ahead of a capitalised endpoint", prefixed.case);
        let reply = send_to(
            &emulator,
            &format!("{}.{endpoint}", prefixed.account),
            Some(ACCOUNT),
            "GET",
            &read_uri(),
            "",
        )
        .await;
        assert_foreign_account_refused(&case, &prefixed.account, &reply);
        for leaked in ["Name", "Bucket", "AccessPointArn", "Alias"] {
            assert!(
                reply.text(leaked).is_none(),
                "case {case:?}: expected the refusal to report no <{leaked}>, got body {}",
                reply.body
            );
        }
    }
}
