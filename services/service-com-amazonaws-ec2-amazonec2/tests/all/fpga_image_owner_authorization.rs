// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for WHO may change an Amazon FPGA Image, and for the AFIs a report of
//! them carries, driven over the wire the service actually speaks: `ec2Query`, through the
//! crate's shared [`super::ec2_query`] harness.
//!
//! The two rules under test:
//!
//! 1. A REPORT CARRIES ONLY THE AFIs THE STORE HOLDS: an AFI exists because an account created
//!    it, and no AFI catalog is published to an account that created none, so
//!    `DescribeFpgaImages` reports nothing at all in a fresh account — for every `Owners`
//!    term, the `amazon` and `aws-marketplace` aliases included — and reports exactly the
//!    stored AFIs the caller may see once the store holds some.
//! 2. AN AFI IS CHANGED BY ITS OWNER: an operation that changes one — the attribute modify,
//!    the attribute reset, the delete — refuses an AFI the account CAN see and does not OWN
//!    with EC2's permission class `AuthFailure`, naming the image it is not authorized for,
//!    and keeps the not-found class for an id that resolves to no AFI the account can see;
//!    the owner's own AFI is changed as asked, and a refused call changes nothing.
//!
//! Each row is a distinct input along what the rules generalise over — which `Owners` term is
//! asked for, how the AFI came to be visible to a caller that does not own it (published to
//! every account, or shared with this one), which changing operation is called, and which
//! attribute it names — so no row is the specification.
//!
//! The AFIs are SEEDED rather than created over the wire, for the reason
//! [`super::fpga_image_tasks_and_volume_io::seed_fpga_image`] records: `CreateFpgaImage` reads
//! the design checkpoint out of Amazon S3 and this emulator holds no Amazon S3 object for any
//! location to name, so it mints no AFI.

use ec2::ops::types::LoadPermission;
use ec2::state::{ComAmazonawsEc2Amazonec2State as Ec2State, EXECUTABLE_BY_ALL};
use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{element, error_code, error_message, indexed};
use super::fpga_image_tasks_and_volume_io::seed_fpga_image;
use super::volume_lifecycle::{p, REGION};

/// Another account, for the AFIs this suite's caller does not own.
const OTHER_ACCOUNT: &str = "210987654321";

/// A value shaped like an AFI id that this service has issued to nothing.
const UNKNOWN_FPGA_IMAGE_ID: &str = "afi-00000000000000000";

/// How an AFI another account owns came to be visible to this caller: what rule 2 has to hold
/// over.
#[derive(Debug, Clone, Copy)]
enum Visibility {
    /// Loadable by every account — the `all` group in its load permissions.
    Public,
    /// Shared with this account alone — a load permission naming it.
    SharedWithCaller,
    /// Neither: an AFI of another account this caller cannot see at all.
    Private,
}

/// One `action` call signed for the Region the suite works in.
async fn op(router: &MultiServiceRouter, action: &str, params: &[(String, String)]) -> (u16, String) {
    super::ec2_query::call(router, REGION, action, params).await
}

/// The AFI ids `DescribeFpgaImages` reports for `params`.
async fn described_ids(
    case: &str,
    router: &MultiServiceRouter,
    params: &[(String, String)],
) -> Vec<String> {
    let (status, body) = op(router, "DescribeFpgaImages", params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: DescribeFpgaImages must succeed, got {status} with body {body}"
    );
    assert_eq!(
        element(&body, "nextToken"),
        None,
        "case {case:?}: a page nothing follows must carry no token, got {body}"
    );
    super::ec2_query::elements(&body, "fpgaImageId")
}

/// Seed one AFI owned by `OTHER_ACCOUNT` with the visibility `visibility` describes, and
/// answer its id.
fn seed_foreign_fpga_image(
    engine: &engine::InMemoryEngine,
    name: &str,
    visibility: Visibility,
) -> String {
    let (fpga_image_id, _) = seed_fpga_image(engine, name);
    let account = engine::emulator_account_id().to_string();
    let store = engine.state::<Ec2State>();
    let mut guard = store.lock();
    let record = guard
        .fpga_images
        .get_mut(&fpga_image_id)
        .expect("the seeded AFI is stored");
    record.view.owner_id = Some(OTHER_ACCOUNT.to_string());
    record.load_permissions = match visibility {
        Visibility::Public => vec![LoadPermission {
            user_id: None,
            // The group that makes a resource public, named the way the handlers read it.
            group: Some(EXECUTABLE_BY_ALL.to_string()),
        }],
        Visibility::SharedWithCaller => vec![LoadPermission {
            user_id: Some(account),
            group: None,
        }],
        Visibility::Private => Vec::new(),
    };
    fpga_image_id
}

/// The name the store holds for `fpga_image_id`, so a refused change can be shown to have
/// changed nothing.
fn stored_name(engine: &engine::InMemoryEngine, fpga_image_id: &str) -> Option<String> {
    engine
        .state::<Ec2State>()
        .lock()
        .fpga_images
        .get(fpga_image_id)
        .and_then(|record| record.view.name.clone())
}

/// Whether the store still holds `fpga_image_id`.
fn is_stored(engine: &engine::InMemoryEngine, fpga_image_id: &str) -> bool {
    engine
        .state::<Ec2State>()
        .lock()
        .fpga_images
        .contains_key(fpga_image_id)
}

/// The parameters each changing operation names one AFI through.
fn change_params(action: &str, fpga_image_id: &str) -> Vec<(String, String)> {
    match action {
        "ModifyFpgaImageAttribute" => vec![
            p("FpgaImageId", fpga_image_id),
            p("Name", "renamed-by-a-caller"),
        ],
        "ResetFpgaImageAttribute" => vec![
            p("FpgaImageId", fpga_image_id),
            p("Attribute", "loadPermission"),
        ],
        _ => vec![p("FpgaImageId", fpga_image_id)],
    }
}

/// The NOT-FOUND sentence `action` words an id that resolves to no AFI this account can see
/// with: EC2 words that cause per operation, so each row carries its own.
fn not_found_sentence(action: &str, fpga_image_id: &str) -> String {
    if action == "ModifyFpgaImageAttribute" {
        return format!("The fpga-image ID '{fpga_image_id}' does not exist");
    }
    format!("Image ID '{fpga_image_id}' not found.")
}

/// Every operation that CHANGES one named AFI.
const CHANGING_ACTIONS: [&str; 3] = [
    "ModifyFpgaImageAttribute",
    "ResetFpgaImageAttribute",
    "DeleteFpgaImage",
];

/// RULE 1: an account that created no AFI is reported none, whatever owner it asks for —
/// there is no published AFI catalog for a report to carry.
#[tokio::test]
async fn an_account_holding_no_afi_is_reported_none_for_every_owner_term() {
    let (router, _engine) = super::ec2_query::emulator();

    // The rows are the `Owners` terms the member documents — "an Amazon Web Services account
    // ID, self (owner is the sender of the request), or an Amazon Web Services owner alias
    // (valid values are amazon | aws-marketplace)" — asked one at a time and together, plus
    // the request that narrows by no owner at all.
    let rows: Vec<(&str, Vec<(String, String)>)> = vec![
        ("no owner term at all", Vec::new()),
        ("self", indexed("Owner", &["self"])),
        ("the calling account by id", indexed("Owner", &[engine::emulator_account_id()])),
        ("another account by id", indexed("Owner", &[OTHER_ACCOUNT])),
        ("the amazon alias", indexed("Owner", &["amazon"])),
        ("the aws-marketplace alias", indexed("Owner", &["aws-marketplace"])),
        (
            "both publisher aliases at once",
            indexed("Owner", &["amazon", "aws-marketplace"]),
        ),
    ];

    for (case, mut params) in rows {
        // A page size the modelled range admits, so the answer is the whole set rather than a
        // page of it.
        params.push(p("MaxResults", "10"));
        let reported = described_ids(case, &router, &params).await;
        assert!(
            reported.is_empty(),
            "case {case:?}: an account that created no AFI holds none to report, got \
             {reported:?}"
        );
    }
}

/// RULE 1: once the store holds AFIs, a report carries exactly those the caller may see, and
/// an owner-alias narrowing selects the stored AFIs carrying that alias.
#[tokio::test]
async fn a_report_carries_exactly_the_stored_afis_the_caller_may_see() {
    let case = "the stored AFIs";
    let (router, engine) = super::ec2_query::emulator();
    let (own, _) = seed_fpga_image(&engine, "owned-by-the-caller");
    let public = seed_foreign_fpga_image(&engine, "published-to-everyone", Visibility::Public);
    let shared = seed_foreign_fpga_image(&engine, "shared-with-the-caller", Visibility::SharedWithCaller);
    let private = seed_foreign_fpga_image(&engine, "another-accounts-own", Visibility::Private);

    let reported = described_ids(case, &router, &[p("MaxResults", "10")]).await;
    let mut expected = vec![own.clone(), public.clone(), shared.clone()];
    expected.sort();
    assert_eq!(
        reported, expected,
        "case {case:?}: expected the AFIs the caller may see in id order, got {reported:?}"
    );
    assert!(
        !reported.contains(&private),
        "case {case:?}: another account's private AFI must not be reported, got {reported:?}"
    );

    // An alias narrows to the stored AFIs that CARRY it, which is none of these: the aliases
    // are not a catalog of their own.
    for alias in ["amazon", "aws-marketplace"] {
        let mut params = indexed("Owner", &[alias]);
        params.push(p("MaxResults", "10"));
        let reported = described_ids(alias, &router, &params).await;
        assert!(
            reported.is_empty(),
            "case {alias:?}: no stored AFI carries that alias, so none may be reported, got \
             {reported:?}"
        );
    }
}

/// RULE 2: an AFI the account can see and does not own is not the caller's to change — every
/// changing operation refuses it `AuthFailure`, naming the image, and changes nothing.
#[tokio::test]
async fn changing_an_afi_the_account_does_not_own_is_an_authorization_refusal() {
    for action in CHANGING_ACTIONS {
        for visibility in [Visibility::Public, Visibility::SharedWithCaller] {
            let case = format!("{action} on a {visibility:?} AFI of another account");
            let (router, engine) = super::ec2_query::emulator();
            let fpga_image_id = seed_foreign_fpga_image(&engine, "not-the-callers", visibility);
            let held = stored_name(&engine, &fpga_image_id);

            let (status, body) = op(&router, action, &change_params(action, &fpga_image_id)).await;
            assert_eq!(
                status, 400,
                "case {case:?}: expected HTTP 400, got {status} with body {body}"
            );
            let code = error_code(&body);
            assert_eq!(
                code, "AuthFailure",
                "case {case:?}: expected AuthFailure, got {code:?} in {body}"
            );
            let message = error_message(&body);
            assert_eq!(
                message,
                format!("Not authorized for images: [{fpga_image_id}]"),
                "case {case:?}: expected the refusal to name the image, got {message:?}"
            );
            assert!(
                is_stored(&engine, &fpga_image_id),
                "case {case:?}: a refused change must leave the AFI stored"
            );
            assert_eq!(
                stored_name(&engine, &fpga_image_id),
                held,
                "case {case:?}: a refused change must leave the AFI as it was"
            );
        }
    }
}

/// RULE 2: the not-found class is kept for an id that resolves to no AFI this account can see
/// — another account's private AFI, whose id this service DID issue, so every one of these
/// operations looks it up — each in the sentence the asking operation words that cause with.
#[tokio::test]
async fn an_id_that_resolves_to_nothing_the_account_can_see_is_not_found() {
    for action in CHANGING_ACTIONS {
        let (router, engine) = super::ec2_query::emulator();
        let private = seed_foreign_fpga_image(&engine, "another-accounts-own", Visibility::Private);

        let case = format!("{action} on another account's private AFI");
        let (status, body) = op(&router, action, &change_params(action, &private)).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} with body {body}"
        );
        let code = error_code(&body);
        assert_eq!(
            code, "InvalidFpgaImageID.NotFound",
            "case {case:?}: expected InvalidFpgaImageID.NotFound, got {code:?} in {body}"
        );
        let message = error_message(&body);
        assert_eq!(
            message,
            not_found_sentence(action, &private),
            "case {case:?}: expected the operation's own not-found sentence, got {message:?}"
        );
        assert!(
            is_stored(&engine, &private),
            "case {case:?}: a refused call must leave another account's AFI stored"
        );
    }

    // A value this service issued to NOTHING is the same class, read the way the attribute
    // modify reads an AFI id — by the SHAPE an EC2 resource id takes, so the all-zero
    // placeholder is looked up rather than refused before the lookup.
    let (router, _engine) = super::ec2_query::emulator();
    let (status, body) = op(
        &router,
        "ModifyFpgaImageAttribute",
        &change_params("ModifyFpgaImageAttribute", UNKNOWN_FPGA_IMAGE_ID),
    )
    .await;
    assert_eq!(
        status, 400,
        "case \"an id issued to nothing\": expected HTTP 400, got {status} with body {body}"
    );
    assert_eq!(
        error_code(&body),
        "InvalidFpgaImageID.NotFound",
        "case \"an id issued to nothing\": expected the not-found class, got {body}"
    );
    assert_eq!(
        error_message(&body),
        not_found_sentence("ModifyFpgaImageAttribute", UNKNOWN_FPGA_IMAGE_ID),
        "case \"an id issued to nothing\": expected the modify's own not-found sentence, got \
         {body}"
    );
}

/// RULE 2: the OWNER's own AFI is changed as asked, so the refusals above are about who owns
/// the AFI rather than about the operations being closed.
#[tokio::test]
async fn the_owners_own_afi_is_changed_as_asked() {
    for action in CHANGING_ACTIONS {
        let (router, engine) = super::ec2_query::emulator();
        let (fpga_image_id, _) = seed_fpga_image(&engine, "owned-by-the-caller");

        let (status, body) = op(&router, action, &change_params(action, &fpga_image_id)).await;
        assert_eq!(
            status, 200,
            "case {action:?}: the owner's own AFI must be changed, got {status} with body {body}"
        );
        match action {
            "ModifyFpgaImageAttribute" => assert_eq!(
                stored_name(&engine, &fpga_image_id).as_deref(),
                Some("renamed-by-a-caller"),
                "case {action:?}: the modify must write the attribute it named"
            ),
            "DeleteFpgaImage" => assert!(
                !is_stored(&engine, &fpga_image_id),
                "case {action:?}: the delete must take the AFI out of the store"
            ),
            _ => assert!(
                is_stored(&engine, &fpga_image_id),
                "case {action:?}: the reset must leave the AFI stored"
            ),
        }
    }
}
