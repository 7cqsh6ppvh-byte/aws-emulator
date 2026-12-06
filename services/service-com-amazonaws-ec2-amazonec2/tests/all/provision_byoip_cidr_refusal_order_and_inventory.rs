// SPDX-License-Identifier: CC0-1.0

//! `ProvisionByoipCidr`'s two REQUEST-level refusals over a store that ALREADY HOLDS a
//! range, and the ceiling the unreadable-range sentence echoes a value to — driven over the
//! wire the service speaks, through the crate's shared [`super::ec2_query`] harness.
//!
//! RULE: a value a request SENT is judged before a parameter the request left OUT, so a
//! `Cidr` that cannot be read as an address range of either family is refused
//! `InvalidParameterValue` with the BYOIP surface's own sentence for an unreadable range —
//! the value taken from the request and cut at the one ceiling this crate echoes a range to
//! ([`service_com_amazonaws_ec2_amazonec2::ops::delete_coip_cidr::MAX_ECHOED_CIDR_CHARS`]) —
//! whether or not the authorization document is there, while a `Cidr` that DOES read and
//! carries no document is refused `MissingParameter` for the document, whatever else is true
//! of the range. Neither refusal is a write: the inventory a later caller reads holds exactly
//! the ranges it held before.
//!
//! SCOPE: only the legs the suites that own this slice do not already assert.
//! [`super::operation_worded_refusals`] and [`super::refusal_class_before_resource_lookup`]
//! pin the ORDER of the two refusals and their wording over an EMPTY store, and
//! [`super::byoip_cidrs`] pins that a refused provision stores nothing there; what is left,
//! and what this suite is for, is the same order over a store a range has already been
//! brought to — the inventory before and after must be the same, non-empty one — and the echo
//! ceiling, which no row of those suites reaches.
//!
//! The unreadable rows differ along HOW a value fails to read as a range (an octet past the
//! dotted quad's size, an IPv4 and an IPv6 prefix length past the address size, a prefix
//! length that is no number, an address with no prefix at all, an IPv6 address with two
//! elisions, and a value longer than the echo ceiling), each asked without the document and
//! with it; the readable rows differ along the family, the published bound and past it, host
//! bits set, and public against reserved space — none of which the document has proven
//! anything about yet. So no single value is the specification.

use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{call, elements, error_code, error_message};

/// The Region every call here is signed for.
const REGION: &str = "us-west-2";

/// The page size the inventory is read in: the largest `DescribeByoipCidrsMaxResults`
/// publishes (`range 1..100`). The member is `@required`, so every read carries one.
const WHOLE_PAGE: &str = "100";

/// The range brought before any refusal, so the inventory under test is NOT empty: a public
/// IPv4 range at the most specific prefix `ProvisionByoipCidrRequest$Cidr` publishes for the
/// family ("The most specific IPv4 prefix that you can specify is /24").
const HELD_RANGE: &str = "81.2.69.0/24";

/// One request's form parameters, as the ec2Query harness takes them.
type Params = Vec<(String, String)>;

/// A `(key, value)` request parameter.
fn p(key: &str, value: impl Into<String>) -> (String, String) {
    (key.to_string(), value.into())
}

/// The form fields of one `ProvisionByoipCidr` call for `cidr`, carrying the authorization
/// document (`CidrAuthorizationContext`) only when `authorized`. Its CONTENTS are proof AWS
/// checks against the range's RPKI ROA, which this emulator cannot reach, so any non-empty
/// document serves.
fn provision_params(cidr: &str, authorized: bool) -> Params {
    let mut params = vec![p("Cidr", cidr)];
    if authorized {
        params.push(p(
            "CidrAuthorizationContext.Message",
            "1|aws|000000000000|81.2.69.0/24|20991231|SHA256|RSAPSS",
        ));
        params.push(p(
            "CidrAuthorizationContext.Signature",
            "signed-authorization-message",
        ));
    }
    params
}

/// Assert that `ProvisionByoipCidr` refuses `params` with HTTP 400, `code` and `message`.
async fn assert_refusal(
    case: &str,
    router: &MultiServiceRouter,
    params: &[(String, String)],
    code: &str,
    message: &str,
) {
    let (status, body) = call(router, REGION, "ProvisionByoipCidr", params).await;
    assert_eq!(
        status, 400,
        "case {case:?}: expected HTTP 400 from ProvisionByoipCidr, got {status} with body \
         {body}"
    );
    let answered_code = error_code(&body);
    assert_eq!(
        answered_code, code,
        "case {case:?}: expected the error code {code:?}, got {answered_code:?} in {body}"
    );
    let answered_message = error_message(&body);
    assert_eq!(
        answered_message, message,
        "case {case:?}: expected the message {message:?}, got {answered_message:?}"
    );
}

/// Every range `DescribeByoipCidrs` reports, in the order it reported them.
///
/// The ranges only, not their states: a brought range's state is the CLOCK's to move, so a
/// read of the inventory must not depend on how long the calls before it took.
async fn inventory(router: &MultiServiceRouter, case: &str) -> Vec<String> {
    let (status, body) = call(
        router,
        REGION,
        "DescribeByoipCidrs",
        &[p("MaxResults", WHOLE_PAGE)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from DescribeByoipCidrs, got {status} with body \
         {body}"
    );
    elements(&body, "cidr")
}

/// A value no address range reads from, longer than the ceiling a refusal echoes a range to:
/// a prefix length of nothing but digits, which parses as no prefix length at all.
fn past_the_echo_ceiling() -> String {
    format!(
        "198.51.100.0/{}",
        "9".repeat(ec2::ops::delete_coip_cidr::MAX_ECHOED_CIDR_CHARS)
    )
}

/// The rule over a store that already holds [`HELD_RANGE`]: each refusal carries the class of
/// the fault it is for, and the inventory reads the same, non-empty page before and after.
#[tokio::test]
async fn the_two_refusals_keep_their_classes_and_leave_the_brought_range_alone() {
    let router = super::ec2_query::emulator().0;

    let (status, body) = call(
        &router,
        REGION,
        "ProvisionByoipCidr",
        &provision_params(HELD_RANGE, true),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {HELD_RANGE:?}: the range the refusals must not disturb has to be brought \
         first, got {status} with body {body}"
    );
    let before = inventory(&router, "before the refusals").await;
    assert_eq!(
        before,
        vec![HELD_RANGE.to_string()],
        "case {HELD_RANGE:?}: the brought range is what the inventory holds, got {before:?}"
    );

    let ceiling = ec2::ops::delete_coip_cidr::MAX_ECHOED_CIDR_CHARS;
    let unreadable: [(&str, String); 7] = [
        (
            "an octet past the size of a dotted quad",
            "999.999.999.0/24".to_string(),
        ),
        (
            "an IPv4 prefix length past the address size",
            "198.51.100.0/33".to_string(),
        ),
        (
            "an IPv6 prefix length past the address size",
            "2001:db8::/129".to_string(),
        ),
        (
            "a prefix length that is no number",
            "198.51.100.0/twenty-four".to_string(),
        ),
        (
            "an address with no prefix length",
            "198.51.100.0".to_string(),
        ),
        (
            "an IPv6 address with two elisions",
            "2001:db8::1::/48".to_string(),
        ),
        ("a value longer than the echo ceiling", past_the_echo_ceiling()),
    ];
    for (case, sent) in &unreadable {
        let echoed: String = sent.chars().take(ceiling).collect();
        let message = format!("The CIDR ({echoed}) is not valid.");
        for authorized in [false, true] {
            assert_refusal(
                &format!("{case}, with the document: {authorized}"),
                &router,
                &provision_params(sent, authorized),
                ec2::state::INVALID_PARAMETER_VALUE,
                &message,
            )
            .await;
        }
    }

    let readable = [
        ("a public IPv4 range at the published bound", "81.2.70.0/24"),
        (
            "a public IPv4 range less specific than the bound",
            "45.33.0.0/16",
        ),
        ("an IPv4 range more specific than the bound", "81.2.71.0/25"),
        ("an IPv4 range with host bits set", "81.2.72.7/24"),
        ("an IPv4 range reserved for documentation", "203.0.113.0/24"),
        ("an IPv6 range at the published bound", "2001:db8::/48"),
    ];
    for (case, sent) in readable {
        assert_refusal(
            &format!("{case}, with no authorization document"),
            &router,
            &provision_params(sent, false),
            ec2::state::MISSING_PARAMETER,
            "You must provide a CidrAuthorizationContext parameter.",
        )
        .await;
    }

    let after = inventory(&router, "after every refusal").await;
    assert_eq!(
        after, before,
        "a refused provision stores nothing, so the inventory reads the same before and \
         after, got {before:?} then {after:?}"
    );
}
