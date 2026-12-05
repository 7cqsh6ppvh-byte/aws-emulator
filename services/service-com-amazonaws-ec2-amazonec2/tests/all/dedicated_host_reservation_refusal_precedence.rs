// SPDX-License-Identifier: CC0-1.0

//! WHEN the two operations that price a reservation for a `HostIdSet` settle their host-id
//! refusal: before the offering the request names is resolved.
//!
//! The rule under test: each of these operations classifies the Dedicated Host ids it was
//! given — shape first, then whether the account holds such a host — and answers that refusal
//! whatever the `OfferingId` beside them names, so the class a client reads for a host id never
//! depends on the offering it asked a price from. `GetHostReservationPurchasePreview` and
//! `PurchaseHostReservation` spell their two codes differently
//! ([`super::dedicated_host_id_refusal_classes::expected_code`]), so the expectation is per
//! operation and neither is the specification for the other.
//!
//! Why it matters beyond the ordering: a client that distinguishes "that is not a host id of
//! mine" from "that host is gone" reads a stable answer for its `HostIdSet` while it is still
//! choosing an offering, rather than an `offeringId` complaint that hides the host defect.
//!
//! The control beside it pins that this is an ORDERING and not a blanket: once every host id
//! resolves, an offering id that names nothing published is refused on the offering's own
//! class, so the host check is a check rather than a swallow.
//!
//! Driven over the wire the service speaks (`ec2Query`, through the crate's shared
//! [`super::ec2_query`] harness), so what is asserted is what a client reads. The rows span
//! what the rule generalises over: HOW the host id fails (outside the printed form, in a
//! published form but never issued, issued and given back, one of each in the same set) times
//! HOW the offering id fails (outside the issued form, another resource's prefix, the all-zero
//! placeholder, a well-formed id the catalogue does not publish) — plus the published offering
//! itself, so no row is the specification.

use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::dedicated_host_id_refusal_classes::{
    REGION, Unresolvable, allocate, expected_code, not_valid_sentence, priced, published_offering,
    release,
};
use super::ec2_query::{call, error_code, error_message};
use super::wire::param;

/// The two operations that take a `HostIdSet` and an `OfferingId` and price a reservation for
/// them — the preview that stores nothing, and the purchase that buys.
const PRICING_ACTIONS: [&str; 2] = [
    "GetHostReservationPurchasePreview",
    "PurchaseHostReservation",
];

/// Offering ids that name no published offering, as `(case, offering id)`.
///
/// They differ in the way they fail: outside the hexadecimal alphabet of an EC2 id, another
/// resource's prefix, no prefix at all, the all-zero placeholder no offering can hold, and a
/// value in the issued offering id form (`hro-` and 17 lowercase hexadecimal digits leading
/// with `0`, as `OfferingId`'s own example `hro-03f707bf363b6b324` reads) that the catalogue
/// the describe publishes does not carry.
const UNPUBLISHED_OFFERING_IDS: [(&str, &str); 5] = [
    ("digits outside hexadecimal", "hro-zzzzzzzzzzzzzzzzz"),
    ("another resource's prefix", "h-0123456789abcdef0"),
    ("not an id at all", "not-an-offering-id"),
    ("the all-zero placeholder", "hro-00000000000000000"),
    ("the issued form, not published", "hro-0fffffffffffffffe"),
];

/// The ways a host id in a request can fail to name a live Dedicated Host of the account, as
/// `(case, ids, how it fails)` — `held` is a host the account holds and `released` one it has
/// given back.
fn host_id_rows<'a>(
    held: &'a str,
    released: &'a str,
) -> Vec<(&'static str, Vec<&'a str>, Unresolvable)> {
    vec![
        (
            "the long id form, never issued",
            vec!["h-0123456789abcdef0"],
            Unresolvable::NeverIssued,
        ),
        (
            "the short id form, never issued",
            vec!["h-89abcdef"],
            Unresolvable::NeverIssued,
        ),
        (
            "the all-zero placeholder",
            vec!["h-00000000000000000"],
            Unresolvable::NeverIssued,
        ),
        (
            "a held host beside one never issued",
            vec![held, "h-0fedcba987654321f"],
            Unresolvable::NeverIssued,
        ),
        (
            "a host the account released",
            vec![released],
            Unresolvable::Released,
        ),
        (
            "not an id at all",
            vec!["not-a-host-id"],
            Unresolvable::OutsideForm,
        ),
        (
            "another resource's prefix",
            vec!["i-0123456789abcdef0"],
            Unresolvable::OutsideForm,
        ),
    ]
}

/// The sentence `action` words its refusal of `host_ids` with, for an id unresolvable in way
/// `kind`: the purchase names the one id its FORM check refused, and every other refusal of
/// either operation names the whole requested SET.
fn expected_message(action: &str, kind: Unresolvable, host_ids: &[&str]) -> String {
    if action == "PurchaseHostReservation" && kind == Unresolvable::OutsideForm {
        let refused = host_ids
            .iter()
            .find(|host_id| !ec2::state::prefixed_id_is_well_formed("h", host_id))
            .copied()
            .unwrap_or_else(|| panic!("a row outside the printed form names such an id"));
        return format!("The dedicated-host ID '{refused}' is malformed");
    }
    not_valid_sentence(host_ids)
}

/// Every offering id a request can carry, published or not, as `(case, offering id)` — the
/// published one read out of the catalogue rather than written here.
fn offering_rows(published: &str) -> Vec<(String, String)> {
    let mut rows = vec![("the published offering".to_string(), published.to_string())];
    rows.extend(
        UNPUBLISHED_OFFERING_IDS
            .iter()
            .map(|(case, offering_id)| ((*case).to_string(), (*offering_id).to_string())),
    );
    rows
}

/// The hosts this suite prices against: one the account holds, and one it has given back.
async fn held_and_released(router: &MultiServiceRouter) -> (String, String) {
    let held = allocate(router, 1).await.remove(0);
    let released = allocate(router, 1).await.remove(0);
    release(router, &released).await;
    (held, released)
}

/// A host id refusal is the one the request's `HostIdSet` earns, whatever offering id sits
/// beside it: the same code and the same sentence for a published offering and for every way
/// an offering id can name nothing.
#[tokio::test]
async fn the_host_id_refusal_does_not_depend_on_the_offering() {
    let (router, _engine) = super::ec2_query::emulator();
    let (held, released) = held_and_released(&router).await;
    let published = published_offering(&router).await;

    for action in PRICING_ACTIONS {
        for (host_case, host_ids, kind) in host_id_rows(&held, &released) {
            let wanted_code = expected_code(action, kind);
            let wanted_message = expected_message(action, kind, &host_ids);
            for (offering_case, offering_id) in offering_rows(&published) {
                let case = format!("{action}: hosts {host_case:?} with offering {offering_case:?}");
                let (status, body) = priced(&router, action, &host_ids, &offering_id).await;
                assert_eq!(
                    status, 400,
                    "case {case:?}: expected HTTP 400, got {status} with body {body}"
                );
                let code = error_code(&body);
                assert_eq!(
                    code, wanted_code,
                    "case {case:?} ({kind:?}): expected {wanted_code:?}, got {code:?} in {body}"
                );
                let message = error_message(&body);
                assert_eq!(
                    message, wanted_message,
                    "case {case:?}: expected {wanted_message:?}, got {message:?} in {body}"
                );
            }
        }
    }
}

/// The ordering is a check and not a swallow: with every host id resolving to a host the
/// account holds, an offering id that names nothing published is refused on the OFFERING's
/// class, naming the parameter and the value the request sent.
#[tokio::test]
async fn a_resolvable_host_set_still_reaches_the_offering_refusal() {
    let (router, _engine) = super::ec2_query::emulator();
    let hosts = allocate(&router, 2).await;
    // Rows differ in how many held hosts the reservation would cover, so the offering refusal
    // is pinned over a set rather than over one host.
    let host_sets: [(&str, Vec<&str>); 2] = [
        ("one held host", vec![hosts[0].as_str()]),
        ("both held hosts", vec![hosts[0].as_str(), hosts[1].as_str()]),
    ];

    for action in PRICING_ACTIONS {
        for (host_case, host_ids) in &host_sets {
            for (offering_case, offering_id) in UNPUBLISHED_OFFERING_IDS {
                let case = format!("{action}: hosts {host_case:?} with offering {offering_case:?}");
                let (status, body) = priced(&router, action, host_ids, offering_id).await;
                assert_eq!(
                    status, 400,
                    "case {case:?}: expected HTTP 400, got {status} with body {body}"
                );
                let code = error_code(&body);
                assert_eq!(
                    code,
                    ec2::state::INVALID_PARAMETER_VALUE,
                    "case {case:?}: expected {expected:?}, got {code:?} in {body}",
                    expected = ec2::state::INVALID_PARAMETER_VALUE
                );
                let message = error_message(&body);
                assert!(
                    message.contains(offering_id) && message.contains("offeringId"),
                    "case {case:?}: the refusal must name offeringId and {offering_id:?}, \
                     got {message:?} in {body}"
                );
            }
        }
    }
}

/// With a host set the account holds and the published offering, the preview is SERVED — so
/// neither check above is a blanket refusal of the pair.
#[tokio::test]
async fn a_held_host_set_and_a_published_offering_are_priced() {
    let (router, _engine) = super::ec2_query::emulator();
    let hosts = allocate(&router, 2).await;
    let published = published_offering(&router).await;

    for (case, host_ids) in [
        ("one held host", vec![hosts[0].as_str()]),
        ("both held hosts", vec![hosts[0].as_str(), hosts[1].as_str()]),
    ] {
        let (status, body) = priced(
            &router,
            "GetHostReservationPurchasePreview",
            &host_ids,
            &published,
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the preview to be served, got {status} with body {body}"
        );
    }
}

/// The published catalogue is what an offering id is resolved against: the describe that
/// publishes it reports the id this suite prices with, and names none of the ids above — asked
/// of the catalogue itself, one id at a time, so the rows are grounded in the service's own
/// catalogue rather than in this file.
#[tokio::test]
async fn the_catalogue_publishes_the_priced_offering_and_none_of_the_others() {
    let (router, _engine) = super::ec2_query::emulator();
    let published = published_offering(&router).await;

    let (status, body) = described_offering(&router, &published).await;
    assert_eq!(
        status, 200,
        "the catalogue must publish {published}, got {status} with body {body}"
    );
    let reported = super::ec2_query::elements(&body, "offeringId");
    assert!(
        reported.contains(&published),
        "the catalogue must report {published:?}, got {reported:?} in {body}"
    );

    for (case, offering_id) in UNPUBLISHED_OFFERING_IDS {
        let (status, body) = described_offering(&router, offering_id).await;
        assert_eq!(
            status, 400,
            "case {case:?}: {offering_id:?} must name no published offering, \
             got {status} with body {body}"
        );
        let code = error_code(&body);
        assert_eq!(
            code,
            ec2::state::INVALID_HOST_RESERVATION_OFFERING_ID_MALFORMED,
            "case {case:?}: expected {expected:?}, got {code:?} in {body}",
            expected = ec2::state::INVALID_HOST_RESERVATION_OFFERING_ID_MALFORMED
        );
    }
}

/// What `DescribeHostReservationOfferings` reports for exactly `offering_id` — the catalogue's
/// own answer about one id, as its status and body.
async fn described_offering(router: &MultiServiceRouter, offering_id: &str) -> (u16, String) {
    call(
        router,
        REGION,
        "DescribeHostReservationOfferings",
        &[param("OfferingId", offering_id)],
    )
    .await
}
