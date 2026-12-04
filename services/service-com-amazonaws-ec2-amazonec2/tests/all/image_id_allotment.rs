// SPDX-License-Identifier: CC0-1.0

//! Cover for the IDS THIS SERVICE ALLOTS TO AMIs, driven over the wire the service actually
//! speaks: `ec2Query` — an `application/x-www-form-urlencoded` POST whose body carries
//! `Action=<Operation>`, answered with XML (README.md / OPERATIONS.md "Wire protocol").
//!
//! The rule under test is that AN AMI ID IS ALLOTTED OUT OF A SPACE FAR WIDER THAN THE IMAGES
//! AN ACCOUNT HOLDS, so no two AMIs of an account carry ids that differ in their LAST
//! hexadecimal digit alone: a value a caller derives from an AMI id by mistyping that digit
//! is an id the account holds no image under, and an operation that resolves an `ImageId`
//! answers it `InvalidAMIID.NotFound` — "The image id '[<id>]' does not exist" — instead of
//! reporting the image next door as if the caller had asked about it.
//!
//! The rows span what the rule generalises over: where the AMI came from (Amazon's published
//! catalog and the account's own registers), WHICH AMI it is (the first, a middle and the last
//! id the catalog holds, and a freshly registered one), WHICH digit the derived id carries
//! (every one of the sixteen values a hexadecimal digit takes) and which operation resolves
//! it (the ancestry walk and the describe).

use ec2::state::INSTANCE_STORE_ROOT_DEVICE_NAME;
use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{call, element, elements, emulator, error_code, error_message};
use super::wire::is_long_id;

/// The Region every call of this suite is signed for.
const REGION: &str = "us-east-1";

/// The HTTP status EC2 answers a refusal about the request's own values with.
const REFUSAL_STATUS: u16 = 400;

/// The code EC2 answers for an AMI id the account can see no image for.
const INVALID_AMI_ID_NOT_FOUND: &str = "InvalidAMIID.NotFound";

/// "amazon" — the owner alias of the AMIs Amazon publishes, as `DescribeImages`'s `Owners`
/// takes it.
const OWNER_AMAZON: &str = "amazon";

/// "self (the sender of the request)" — the `Owners` term that names the calling account.
const OWNER_SELF: &str = "self";

/// The digits the suffix of an EC2 resource id is written in: EC2 prints an id as its prefix
/// and lowercase hexadecimal digits (the model's own id patterns read like
/// `^ami-([0-9a-f]{8}|[0-9a-f]{17})$`), so these sixteen are every value its LAST digit can
/// take and every id a single-digit typo of an AMI id can land on.
const HEX_DIGITS: [char; 16] = [
    '0', '1', '2', '3', '4', '5', '6', '7', '8', '9', 'a', 'b', 'c', 'd', 'e', 'f',
];

/// One `(key, value)` request parameter.
fn p(key: &str, value: &str) -> (String, String) {
    (key.to_string(), value.to_string())
}

/// One `action` call signed for the Region this suite works in.
async fn op(router: &MultiServiceRouter, action: &str, params: &[(String, String)]) -> (u16, String) {
    call(router, REGION, action, params).await
}

/// Every `ImageId` `DescribeImages` reports for the owners `owners`, in the order it reports
/// them.
async fn image_ids(router: &MultiServiceRouter, case: &str, owners: &[&str]) -> Vec<String> {
    let mut params: Vec<(String, String)> = owners
        .iter()
        .enumerate()
        .map(|(index, owner)| p(&format!("Owner.{}", index + 1), owner))
        .collect();
    // "Specifies whether to include deprecated AMIs" / "disabled AMIs"
    // (`DescribeImagesRequest$IncludeDeprecated`, `$IncludeDisabled`): the rule is about every
    // id the account's AMIs carry, so the ones a default describe leaves out are asked for.
    params.push(p("IncludeDeprecated", "true"));
    params.push(p("IncludeDisabled", "true"));
    let (status, body) = op(router, "DescribeImages", &params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from DescribeImages, got {status} with body {body}"
    );
    let ids = elements(&body, "imageId");
    assert!(
        !ids.is_empty(),
        "case {case:?}: the account must see at least one AMI, got body {body}"
    );
    ids
}

/// `image_id` with its last hexadecimal digit replaced by `digit` — the id a caller mistyping
/// that digit sends.
fn with_last_digit(image_id: &str, digit: char) -> String {
    let mut derived: String = image_id.chars().collect();
    derived.pop();
    derived.push(digit);
    derived
}

/// Register one instance store-backed AMI of the calling account under `name`, and answer the
/// `ImageId` it was allotted — an AMI whose root device no mapping restores, so the register
/// needs no snapshot of its own.
async fn register(router: &MultiServiceRouter, case: &str, name: &str) -> String {
    let (status, body) = op(
        router,
        "RegisterImage",
        &[
            p("Name", name),
            p("RootDeviceName", INSTANCE_STORE_ROOT_DEVICE_NAME),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from RegisterImage, got {status} with body {body}"
    );
    let image_id = element(&body, "imageId")
        .unwrap_or_else(|| panic!("case {case:?}: no imageId in {body}"));
    assert!(
        is_long_id("ami", &image_id),
        "case {case:?}: expected an AMI id in the long form EC2 issues, got {image_id:?}"
    );
    image_id
}

/// The ids of the ancestry chain `GetImageAncestry` reports for `image_id`, asserting the read
/// succeeded.
async fn ancestry_chain(router: &MultiServiceRouter, case: &str, image_id: &str) -> Vec<String> {
    let (status, body) = op(router, "GetImageAncestry", &[p("ImageId", image_id)]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from GetImageAncestry of {image_id}, got {status} \
         with body {body}"
    );
    elements(&body, "imageId")
}

/// Assert that `action` refuses `image_id` as an image that does not exist: HTTP 400,
/// `InvalidAMIID.NotFound`, and EC2's own sentence for the ids it could not resolve, which
/// brackets the id the REQUEST carried.
async fn refuses_as_absent(
    router: &MultiServiceRouter,
    case: &str,
    action: &str,
    params: &[(String, String)],
    image_id: &str,
) {
    let (status, body) = op(router, action, params).await;
    assert_eq!(
        status, REFUSAL_STATUS,
        "case {case:?} on {action}: expected HTTP {REFUSAL_STATUS} for {image_id}, got {status} \
         with body {body}"
    );
    let code = error_code(&body);
    assert_eq!(
        code, INVALID_AMI_ID_NOT_FOUND,
        "case {case:?} on {action}: expected the code {INVALID_AMI_ID_NOT_FOUND:?} for \
         {image_id}, got {code:?} in {body}"
    );
    let message = error_message(&body);
    let expected = format!("The image id '[{image_id}]' does not exist");
    assert_eq!(
        message, expected,
        "case {case:?} on {action}: expected the message {expected:?}, got {message:?}"
    );
}

/// Rule 1: no two AMIs an account can see carry ids that differ in their last hexadecimal
/// digit alone — neither among the AMIs Amazon publishes nor among the ones the account
/// registers for itself.
#[tokio::test]
async fn no_two_ami_ids_differ_in_their_last_digit_alone() {
    let (router, _engine) = emulator();

    // The account's own registers go in beside the published catalog, so the rule is asserted
    // over both the ids this store was seeded with and the ids it allots on request.
    for index in 0..4 {
        register(
            &router,
            "the account's own AMIs",
            &format!("ami-id-allotment-own-{index}"),
        )
        .await;
    }

    let ids = image_ids(
        &router,
        "every AMI the account can see",
        &[OWNER_AMAZON, OWNER_SELF],
    )
    .await;
    assert!(
        ids.len() > 1,
        "the rule is about TWO ids, so the account must see more than one AMI, got {ids:?}"
    );

    // Two ids differ in their last digit alone exactly when everything BEFORE that digit is
    // the same, so the ids are grouped on that prefix: a group holding two ids is a pair a
    // single-digit typo turns into each other.
    let mut by_prefix: std::collections::BTreeMap<String, Vec<String>> =
        std::collections::BTreeMap::new();
    for image_id in &ids {
        assert!(
            is_long_id("ami", image_id),
            "case {image_id:?}: expected an AMI id in the long form EC2 issues"
        );
        let prefix: String = image_id[..image_id.len() - 1].to_string();
        by_prefix.entry(prefix).or_default().push(image_id.clone());
    }
    for (prefix, group) in &by_prefix {
        assert_eq!(
            group.len(),
            1,
            "case {prefix:?}: no two AMI ids may differ in their last digit alone, got {group:?}"
        );
    }
}

/// Rule 2: an id derived from an AMI's by mistyping its last hexadecimal digit names no image,
/// so the operations that resolve an `ImageId` refuse it as an image that does not exist
/// rather than reporting the AMI next door.
#[tokio::test]
async fn an_id_one_digit_from_an_amis_is_refused_as_an_image_that_does_not_exist() {
    let (router, _engine) = emulator();
    let own = register(&router, "an AMI the account registered", "ami-id-allotment-probe").await;
    let published = image_ids(&router, "the published catalog", &[OWNER_AMAZON]).await;

    // Rows: WHICH AMI the derived id is one digit away from. The first, a middle and the last
    // id of the published catalog — the three positions a run of allotted ids has — and one
    // the account registered itself, so neither the seeded catalog nor the live mint is the
    // whole rule.
    let middle = published
        .get(published.len() / 2)
        .cloned()
        .unwrap_or_default();
    let last = published.last().cloned().unwrap_or_default();
    let cases: Vec<(&str, String)> = vec![
        ("the first AMI of the published catalog", published[0].clone()),
        ("an AMI in the middle of the published catalog", middle),
        ("the last AMI of the published catalog", last),
        ("an AMI the account registered itself", own),
    ];

    for (case, image_id) in cases {
        // The AMI itself resolves, and the chain it reports starts with it: the refusals below
        // are about the ids NEXT to it, not about an id this service cannot read.
        let chain = ancestry_chain(&router, case, &image_id).await;
        assert_eq!(
            chain.first().map(String::as_str),
            Some(image_id.as_str()),
            "case {case:?}: the chain of {image_id} must start with it, got {chain:?}"
        );

        for digit in HEX_DIGITS {
            let derived = with_last_digit(&image_id, digit);
            if derived == image_id {
                continue;
            }
            refuses_as_absent(
                &router,
                case,
                "GetImageAncestry",
                &[p("ImageId", &derived)],
                &derived,
            )
            .await;
            refuses_as_absent(
                &router,
                case,
                "DescribeImages",
                &[p("ImageId.1", &derived)],
                &derived,
            )
            .await;
        }

        // The refusals changed nothing: the AMI still reports the chain it reported before.
        let after = ancestry_chain(&router, case, &image_id).await;
        assert_eq!(
            after, chain,
            "case {case:?}: the refusals must leave the AMI's own chain alone, got {after:?}"
        );
    }
}

/// Rule 3: the id each register is allotted climbs CLEAR of every AMI the account already
/// holds — publication order is still id order, no id is handed out twice, and every one of
/// them resolves.
#[tokio::test]
async fn each_register_is_allotted_an_id_clear_of_every_ami_the_account_holds() {
    let (router, _engine) = emulator();
    let before = image_ids(&router, "the catalog before the registers", &[OWNER_AMAZON]).await;
    let highest_before = before
        .iter()
        .max()
        .cloned()
        .expect("the published catalog holds at least one AMI");

    // Rows: four registers in a row, so the rule is read over a SEQUENCE of allotments rather
    // than over one.
    let mut allotted: Vec<String> = Vec::new();
    for index in 0..4 {
        let case = "a register of the account's own";
        let image_id = register(&router, case, &format!("ami-id-allotment-climb-{index}")).await;
        assert!(
            image_id > highest_before,
            "case {case:?} {index}: {image_id} must be allotted above every AMI the account \
             already held, the highest being {highest_before}"
        );
        if let Some(previous) = allotted.last() {
            assert!(
                &image_id > previous,
                "case {case:?} {index}: {image_id} must be allotted above the register before \
                 it ({previous})"
            );
        }
        assert!(
            !allotted.contains(&image_id),
            "case {case:?} {index}: {image_id} was allotted twice, after {allotted:?}"
        );
        // The id resolves to the image it was allotted for: an allotment is only real if the
        // AMI reads back under it.
        let chain = ancestry_chain(&router, case, &image_id).await;
        assert_eq!(
            chain.first().map(String::as_str),
            Some(image_id.as_str()),
            "case {case:?} {index}: the chain of {image_id} must start with it, got {chain:?}"
        );
        allotted.push(image_id);
    }

    // And every id the account can see is still there afterwards: a climb spends new
    // identifiers rather than re-using the catalog's.
    let after = image_ids(&router, "the catalog after the registers", &[OWNER_AMAZON]).await;
    assert_eq!(
        after, before,
        "the registers must leave the published catalog's own ids alone"
    );
}
