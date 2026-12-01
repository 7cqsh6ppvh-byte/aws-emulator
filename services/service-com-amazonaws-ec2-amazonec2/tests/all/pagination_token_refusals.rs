// SPDX-License-Identifier: CC0-1.0

//! How a paged EC2 describe refuses a `NextToken` it cannot resume from, over the wire the
//! service speaks (`ec2Query`, answered with XML).
//!
//! The rule under test has two stages, and WHICH stage a value falls at is decided by the
//! value alone:
//!
//! 1. A value that is not written in the text a pagination token is written in — base64, the
//!    encoding a `NextToken` carries its opaque bytes as — is not a pagination token at all,
//!    so it is refused as the request PARAMETER it is: HTTP 400 `InvalidParameterValue`, in
//!    the sentence recorded for that operation. The reads whose parameter layer names the
//!    member word it `Value ( <token> ) for parameter NextToken is invalid. The token is
//!    invalid.`, naming the value the REQUEST sent; `DescribeVolumes` reports the parse
//!    itself, `Unable to parse pagination token`, with no variable part.
//! 2. A value written in that text which names no position this service can resume from IS a
//!    pagination token, and is refused as one: HTTP 400 `InvalidPaginationToken`, `The passed
//!    pagination token is invalid`, repeating no part of the value.
//!
//! A read whose own wording for stage 1 has not been recorded answers the stage-2 refusal for
//! both, which is what `DescribeInstances` is here as the control for.
//!
//! Every table row is a distinct input along what the rule generalises over — which character
//! takes a value out of the token text, how long the value is, which operation reads it — and
//! the last test closes the loop: a token one of these reads MINTED is resumed rather than
//! refused, so the refusals above are about values no page named.

use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{element, error_code, error_message};

/// The Region every call here is signed for — the one the default network of a fresh account
/// is seeded for, so the paged reads below report something.
const REGION: &str = "us-east-1";

/// EC2's sentence for stage 2: fixed, with no part of the value in it.
const PAGINATION_TOKEN_SENTENCE: &str = "The passed pagination token is invalid";

/// EC2's code for stage 2.
const INVALID_PAGINATION_TOKEN: &str = "InvalidPaginationToken";

/// EC2's code for stage 1: a value a request parameter cannot carry.
const INVALID_PARAMETER_VALUE: &str = "InvalidParameterValue";

/// `DescribeVolumes`' sentence for stage 1: the parse, named of nothing in the request.
const UNABLE_TO_PARSE: &str = "Unable to parse pagination token";

/// The most characters of a caller-chosen value the parameter sentence repeats back.
const MAX_ECHOED_CHARS: usize = 256;

/// The parameter sentence for `token`, as the reads that name the member word it.
fn parameter_sentence(token: &str) -> String {
    let echoed: String = token.chars().take(MAX_ECHOED_CHARS).collect();
    format!("Value ( {echoed} ) for parameter NextToken is invalid. The token is invalid.")
}

/// One `action` call carrying just `NextToken`, as its HTTP status and XML body.
async fn describe_with_token(
    router: &MultiServiceRouter,
    action: &str,
    token: &str,
) -> (u16, String) {
    super::ec2_query::call(
        router,
        REGION,
        action,
        &[("NextToken".to_string(), token.to_string())],
    )
    .await
}

/// Assert `action` refuses `token` with `code` and `message`, and nothing else.
async fn assert_refused(
    router: &MultiServiceRouter,
    case: &str,
    action: &str,
    token: &str,
    code: &str,
    message: &str,
) {
    let (status, body) = describe_with_token(router, action, token).await;
    assert_eq!(
        status, 400,
        "case {case:?}: expected HTTP 400, got {status} with body {body}"
    );
    assert_eq!(
        error_code(&body),
        code,
        "case {case:?}: expected code {code}, got {body}"
    );
    assert_eq!(
        error_message(&body),
        message,
        "case {case:?}: expected message {message:?}, got {:?}",
        error_message(&body)
    );
}

/// The values that are NOT written in the text a pagination token is written in, one row per
/// way a value leaves that text: the hyphen and the underscore (which base64url carries and
/// base64 does not), a space, a colon, a dot, a bare resource id a caller might guess the
/// token is, text with a non-ASCII character, and a value far longer than any token this
/// service mints — the row that shows the echo is bounded.
fn values_outside_the_token_text() -> Vec<(String, String)> {
    let mut rows: Vec<(String, String)> = [
        "garbage-not-a-token",
        "not_a_token",
        "a token with a space",
        "ec2-1:0000000000000000:sg-0123456789abcdef0",
        "token.with.dots",
        "sg-0123456789abcdef0",
        "tøken",
    ]
    .iter()
    .map(|value| ((*value).to_string(), (*value).to_string()))
    .collect();
    rows.push((
        "a value 300 characters long".to_string(),
        "-".repeat(300),
    ));
    rows
}

/// The values that ARE written in that text but name no page: hexadecimal this service never
/// minted (the shape its own tokens take), a resource id's hex without the marker and
/// checksum a minted token carries, base64 with its padding, a single character, the empty
/// value — which carries no token at all — and a long run of one letter.
fn values_inside_the_token_text() -> Vec<(String, String)> {
    let forged_marker = ::hex::encode("ec2-1:0000000000000000:sg-0123456789abcdef0");
    vec![
        ("hexadecimal of nothing".to_string(), "00".to_string()),
        ("a longer hexadecimal".to_string(), "deadbeef".to_string()),
        (
            "a resource id hex-encoded".to_string(),
            ::hex::encode("sg-0123456789abcdef0"),
        ),
        (
            "this service's own marker with a wrong checksum".to_string(),
            forged_marker,
        ),
        ("base64 with padding".to_string(), "YWJjZA==".to_string()),
        ("one character".to_string(), "Z".to_string()),
        ("the empty value".to_string(), String::new()),
        ("1024 characters".to_string(), "z".repeat(1024)),
    ]
}

/// The reads whose parameter layer NAMES the member refuse a value outside the token text as
/// that parameter: `InvalidParameterValue`, carrying the value the request sent.
#[tokio::test]
async fn a_value_that_is_not_a_token_is_refused_as_the_parameter_that_carried_it() {
    let (router, _engine) = super::ec2_query::emulator();

    for action in ["DescribeSecurityGroups", "DescribeSubnets"] {
        for (label, value) in values_outside_the_token_text() {
            let case = format!("{action} with {label}");
            assert_refused(
                &router,
                &case,
                action,
                &value,
                INVALID_PARAMETER_VALUE,
                &parameter_sentence(&value),
            )
            .await;
        }
    }
}

/// `DescribeVolumes` refuses the same class as a PARSE it could not make:
/// `InvalidParameterValue` with one fixed sentence, naming nothing of the request.
#[tokio::test]
async fn describe_volumes_reports_a_value_that_is_not_a_token_as_an_unparsable_one() {
    let (router, _engine) = super::ec2_query::emulator();

    for (label, value) in values_outside_the_token_text() {
        let case = format!("DescribeVolumes with {label}");
        assert_refused(
            &router,
            &case,
            "DescribeVolumes",
            &value,
            INVALID_PARAMETER_VALUE,
            UNABLE_TO_PARSE,
        )
        .await;
    }
}

/// A value written in the token text that names no page is refused as a pagination token by
/// every one of these reads, in the one sentence that carries no part of it — including the
/// read whose stage-1 wording has not been recorded (`DescribeInstances`), which answers this
/// refusal for both stages.
#[tokio::test]
async fn a_token_shaped_value_that_names_no_page_is_refused_as_a_pagination_token() {
    let (router, _engine) = super::ec2_query::emulator();

    for action in [
        "DescribeSecurityGroups",
        "DescribeSubnets",
        "DescribeVolumes",
        "DescribeInstances",
    ] {
        for (label, value) in values_inside_the_token_text() {
            let case = format!("{action} with {label}");
            assert_refused(
                &router,
                &case,
                action,
                &value,
                INVALID_PAGINATION_TOKEN,
                PAGINATION_TOKEN_SENTENCE,
            )
            .await;
        }
    }
}

/// The read whose stage-1 wording has NOT been recorded keeps answering the pagination-token
/// refusal for a value outside the token text too: the parameter sentences above are each
/// operation's own, not a new rule for the whole service.
#[tokio::test]
async fn a_read_without_a_recorded_parameter_sentence_keeps_the_pagination_token_refusal() {
    let (router, _engine) = super::ec2_query::emulator();

    for (label, value) in values_outside_the_token_text() {
        let case = format!("DescribeInstances with {label}");
        assert_refused(
            &router,
            &case,
            "DescribeInstances",
            &value,
            INVALID_PAGINATION_TOKEN,
            PAGINATION_TOKEN_SENTENCE,
        )
        .await;
    }
}

/// The echo is BOUNDED: a value far longer than any token this service mints is named only to
/// the first 256 characters, so a refusal cannot be grown by the request that caused it.
#[tokio::test]
async fn the_parameter_sentence_names_at_most_the_first_256_characters() {
    let (router, _engine) = super::ec2_query::emulator();

    for length in [MAX_ECHOED_CHARS - 1, MAX_ECHOED_CHARS, MAX_ECHOED_CHARS + 1, 4_096] {
        let value = "-".repeat(length);
        let case = format!("DescribeSubnets with {length} characters");
        let (status, body) = describe_with_token(&router, "DescribeSubnets", &value).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} with body {body}"
        );
        let message = error_message(&body);
        let echoed = length.min(MAX_ECHOED_CHARS);
        assert_eq!(
            message,
            format!("Value ( {} ) for parameter NextToken is invalid. The token is invalid.", "-".repeat(echoed)),
            "case {case:?}: expected the value named to {echoed} characters, got {message:?}"
        );
    }
}

/// And the loop closes: a token one of these reads MINTED is resumed rather than refused, so
/// the refusals above are about values that name no page and not about paging itself.
#[tokio::test]
async fn a_token_this_service_minted_resumes_the_walk() {
    let (router, _engine) = super::ec2_query::emulator();

    // A fresh account already holds the default network of its Region, so each of these reads
    // reports at least one resource: asking for one item at a time mints a token.
    for (action, item) in [
        ("DescribeSecurityGroups", "groupId"),
        ("DescribeSubnets", "subnetId"),
    ] {
        let (status, body) = super::ec2_query::call(
            &router,
            REGION,
            action,
            &[("MaxResults".to_string(), "5".to_string())],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {action}: expected HTTP 200, got {status} with body {body}"
        );
        let token = element(&body, "nextToken").unwrap_or_else(|| {
            panic!("case {action}: a page that reported {item} carries a token: {body}")
        });

        let (resumed_status, resumed) = describe_with_token(&router, action, &token).await;
        assert_eq!(
            resumed_status, 200,
            "case {action}: a minted token resumes the walk, got {resumed_status} with body \
             {resumed}"
        );
    }
}

/// The crate's own reading of the two stages, asserted on the predicate the refusals are
/// chosen by, so the table rows above and the service agree on which values are token text.
#[test]
fn the_token_text_predicate_separates_the_two_stages() {
    for (label, value) in values_inside_the_token_text() {
        assert!(
            ec2::state::pagination_token_is_well_formed(&value),
            "case {label:?}: {value:?} is written in the token text"
        );
    }
    for (label, value) in values_outside_the_token_text() {
        assert!(
            !ec2::state::pagination_token_is_well_formed(&value),
            "case {label:?}: {value:?} is not written in the token text"
        );
    }
}
