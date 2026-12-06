// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for the WORDING of `DescribePrefixLists`'s not-found refusal — the legacy
//! read of the Amazon Web Services SERVICE prefix lists a Region publishes — driven over the
//! wire the service actually speaks: `ec2Query` — an `application/x-www-form-urlencoded` POST
//! whose body carries `Action=DescribePrefixLists`, answered with XML (README.md /
//! OPERATIONS.md "Wire protocol").
//!
//! The rule under test: EC2 words a not-found by the SURFACE that was asked, and this surface
//! refuses a `PrefixListIds` entry it cannot resolve with HTTP 400
//! `InvalidPrefixListId.NotFound` and `The Prefix List Id '<id>' does not exist` — fixed text
//! around the single variable part, the id taken verbatim from the request, with no terminating
//! full stop. The managed-prefix-list surface words the same class its own way, so the two
//! sentences are asserted apart.
//!
//! The rows differ along what that generalises over: WHY the id resolves to nothing (a
//! well-formed id of each length EC2 mints, a list another Region publishes, a value that is no
//! prefix list id at all) and WHERE in `PrefixListIds` the offending id sits. The controls are
//! that an id the Region does publish is still reported by its own id, and that a refused read
//! reports no prefix list at all.

use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{element, elements, error_code, error_message, indexed};
use super::wire::Param;

/// The Region the reads here are signed for: a service prefix list is a fact of the Region the
/// request was made in.
const REGION: &str = "us-east-1";

/// Another Region, whose published lists carry ids this Region's read cannot resolve.
const OTHER_REGION: &str = "eu-west-1";

/// One `DescribePrefixLists` in `region` carrying `params`.
async fn describe(
    router: &MultiServiceRouter,
    region: &str,
    params: &[Param],
) -> (u16, String) {
    super::ec2_query::call(router, region, "DescribePrefixLists", params).await
}

/// The first prefix list id `region` publishes.
async fn published_id(router: &MultiServiceRouter, region: &str) -> String {
    let (status, body) = describe(router, region, &[]).await;
    assert_eq!(
        status, 200,
        "reading {region}'s published lists: expected HTTP 200, got {status} with body {body}"
    );
    element(&body, "prefixListId")
        .unwrap_or_else(|| panic!("{region} published no prefix list at all: {body}"))
}

#[tokio::test]
async fn an_unresolvable_service_prefix_list_id_is_refused_in_aws_wording() {
    let (router, _engine) = super::ec2_query::emulator();
    let known = published_id(&router, REGION).await;
    let other_region = published_id(&router, OTHER_REGION).await;

    // (why the id resolves to nothing, the ids the request names, the one it is refused for)
    let cases: Vec<(String, Vec<String>, String)> = vec![
        (
            "a short id nothing publishes".to_string(),
            vec!["pl-00000000".to_string()],
            "pl-00000000".to_string(),
        ),
        (
            "a long id nothing publishes".to_string(),
            vec!["pl-0123456789abcdef0".to_string()],
            "pl-0123456789abcdef0".to_string(),
        ),
        (
            "a list another Region publishes".to_string(),
            vec![other_region.clone()],
            other_region.clone(),
        ),
        (
            "a value that is no prefix list id".to_string(),
            vec!["com.amazonaws.us-east-1.s3".to_string()],
            "com.amazonaws.us-east-1.s3".to_string(),
        ),
        (
            "the unknown id after a published one".to_string(),
            vec![known.clone(), "pl-ffffffff".to_string()],
            "pl-ffffffff".to_string(),
        ),
        (
            "the unknown id before a published one".to_string(),
            vec!["pl-eeeeeeee".to_string(), known.clone()],
            "pl-eeeeeeee".to_string(),
        ),
    ];

    for (case, ids, offending) in cases {
        let named: Vec<&str> = ids.iter().map(String::as_str).collect();
        let (status, body) = describe(&router, REGION, &indexed("PrefixListId", &named)).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} with body {body}"
        );
        assert_eq!(
            error_code(&body),
            ec2::state::INVALID_PREFIX_LIST_ID_NOT_FOUND_SERVICE_READ,
            "case {case:?}: expected {code}, got {body}",
            code = ec2::state::INVALID_PREFIX_LIST_ID_NOT_FOUND_SERVICE_READ
        );
        let expected = format!("The Prefix List Id '{offending}' does not exist");
        let message = error_message(&body);
        assert_eq!(
            message, expected,
            "case {case:?}: expected {expected:?}, got {message:?}"
        );
        assert!(
            !message.ends_with('.'),
            "case {case:?}: this surface's sentence carries no terminating full stop, got \
             {message:?}"
        );
        // A refused read reports no prefix list at all, not the resolvable ones beside it.
        assert!(
            elements(&body, "prefixListId").is_empty(),
            "case {case:?}: a refused read must report no prefix list, got {body}"
        );
    }

    // The two surfaces word the class their own way, so a client keying off the text can still
    // tell which read refused it.
    assert_ne!(
        ec2::state::service_prefix_list_does_not_exist_message("pl-00000000"),
        ec2::state::prefix_list_does_not_exist_message("pl-00000000"),
        "the legacy read and the managed surface word one class their own way"
    );

    // The control: an id the Region publishes is still reported by its own id.
    let (status, body) = describe(&router, REGION, &indexed("PrefixListId", &[known.as_str()])).await;
    assert_eq!(
        (status, elements(&body, "prefixListId")),
        (200, vec![known.clone()]),
        "a published id must still be reported by its own id, got {body}"
    );
}
