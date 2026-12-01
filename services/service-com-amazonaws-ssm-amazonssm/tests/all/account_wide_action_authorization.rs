// SPDX-License-Identifier: CC0-1.0

//! WHO MAY LIST what this endpoint holds: the readers whose IAM action is published with NO
//! resource type, decided against every resource of this service in the Region rather than
//! against any one record.
//!
//! RULE under test: **an action published with no resource type does not support
//! resource-level permissions, so a call of it is authorized against the account-wide
//! resource of the service — `arn:aws:ssm:<region>:<account>:*` — which only a statement
//! covering every resource can allow: a statement allowing the action on ONE parameter's or
//! document's ARN does not authorize it, and the call is refused `AccessDeniedException`
//! (HTTP 400) naming the principal, the action, that account-wide resource and the rule that
//! withheld the grant.**
//!
//! Why it matters beyond the refusal itself: discovery is what a scoped policy exists to
//! withhold. An emulator that serves a resource-scoped principal the whole parameter or
//! document catalogue of the account leaks exactly the enumeration the policy was written to
//! prevent, and the author cannot tell the scoped policy from the account-wide one because
//! both answer 200.
//!
//! Every case goes through the front door: `AmazonSSM.<Operation>` over `awsJson1_1`, signed
//! with the access key id of the principal under test, with the roles and their policies made
//! through IAM's own `awsQuery` operations and the sessions minted by STS's `AssumeRole` — so
//! the documents this service reads are the ones those services wrote.
//!
//! The rows differ along what the rule generalises over: WHICH call is made (the parameter
//! listing and the document listing — the two operations of this service whose action the
//! published catalogue of resourceless actions names), the KIND of principal (the account's
//! own published credential and assumed-role sessions), and what the principal's policy says
//! (nothing, every action on every resource, every action on the account-wide resource of
//! this service alone, every action on ONE parameter's and ONE document's ARN, and an
//! explicit deny of the two listings on top of a grant of everything).

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::identity_refusal::{not_authorized, ssm_action, Decided};
use crate::just_in_time_node_access::{assumed_role, call_as, emulator, Principal};
use crate::parameter_store::{call, error_code, error_message, ACCOUNT, DOCUMENT_CONTENT, REGION};

/// The parameter and the document the scoped policy below names — the positive controls that
/// show such a policy IS in force, since the calls that address them are served to it.
const PARAMETER: &str = "/listing/entry";
const DOCUMENT: &str = "listing-probe-document";

/// The access key id the account's own published credential presents: neither IAM nor STS
/// holds a record for it, so it resolves to the account's ambient identity, which carries no
/// identity-based policy.
const ACCOUNT_KEY: &str = "AKIDTEST";

/// The ARN of the parameter `name`: `arn:aws:ssm:<region>:<account>:parameter/Dev/DBServer` —
/// a hierarchical name keeps its whole path after the `parameter/` prefix (`Parameter$ARN`).
fn parameter_arn(name: &str) -> String {
    format!("arn:aws:ssm:{REGION}:{ACCOUNT}:parameter{name}")
}

/// The ARN of the document `name`: `arn:aws:ssm:<region>:<account>:document/<name>`.
fn document_arn(name: &str) -> String {
    format!("arn:aws:ssm:{REGION}:{ACCOUNT}:document/{name}")
}

/// The resource an action that takes no resource type is decided against: every resource of
/// this service in the Region, the resource field spelled with IAM's own wildcard.
fn every_resource() -> String {
    format!("arn:aws:ssm:{REGION}:{ACCOUNT}:*")
}

/// One call under test: the operation and the body that calls it. Both are decided about the
/// same resource — the account-wide one — because neither action takes a resource type.
struct Listing {
    case: &'static str,
    operation: &'static str,
    body: Value,
}

/// The two listings of this service whose action the published catalogue of resourceless
/// actions names (`ssm:DescribeParameters`, `ssm:ListDocuments`).
fn listings() -> Vec<Listing> {
    vec![
        Listing {
            case: "the parameter listing",
            operation: "DescribeParameters",
            body: json!({ "ParameterFilters": [{ "Key": "Name", "Values": [PARAMETER] }] }),
        },
        Listing {
            case: "the document listing",
            operation: "ListDocuments",
            body: json!({ "MaxResults": 50 }),
        },
    ]
}

/// Write the parameter and register the document the rows address, with the account's own
/// credential — the caller the decision cannot bound, so the seeding says nothing about the
/// rows.
async fn seed(router: &MultiServiceRouter) {
    let (status, body) = call(
        router,
        "PutParameter",
        &json!({ "Name": PARAMETER, "Value": "held", "Type": "String" }),
    )
    .await;
    assert_eq!(
        status, 200,
        "seeding {PARAMETER:?}: expected PutParameter to succeed, got {status} {body}"
    );
    let (status, body) = call(
        router,
        "CreateDocument",
        &json!({
            "Name": DOCUMENT,
            "DocumentType": "Command",
            "Content": DOCUMENT_CONTENT,
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "seeding {DOCUMENT:?}: expected CreateDocument to succeed, got {status} {body}"
    );
}

/// RULE: both listings are decided against the account-wide resource of this service, so only
/// a statement covering every resource allows them.
#[tokio::test]
async fn a_listing_is_decided_against_every_resource_of_the_region() {
    let router = emulator();
    seed(&router).await;

    // Every action of this service on every resource: the grant an administrator carries.
    let allow_every_resource = r#"{"Version":"2012-10-17","Statement":[
        {"Effect":"Allow","Action":"ssm:*","Resource":"*"}]}"#;
    // The same actions on the account-wide resource of THIS service, spelled as an ARN: the
    // narrowest statement that still covers an action taking no resource type.
    let allow_the_account_wide_resource = format!(
        r#"{{"Version":"2012-10-17","Statement":[{{"Effect":"Allow",
        "Action":"ssm:*","Resource":"{}"}}]}}"#,
        every_resource()
    );
    // The same actions on ONE parameter's and ONE document's ARN: the scoped policy, whose
    // positive controls below show it is in force.
    let allow_one_of_each = format!(
        r#"{{"Version":"2012-10-17","Statement":[{{"Effect":"Allow",
        "Action":"ssm:*","Resource":["{}","{}"]}}]}}"#,
        parameter_arn(PARAMETER),
        document_arn(DOCUMENT)
    );
    // A grant of everything with an explicit deny of the two listings on top of it.
    let deny_the_listings = r#"{"Version":"2012-10-17","Statement":[
        {"Effect":"Allow","Action":"ssm:*","Resource":"*"},
        {"Effect":"Deny","Action":["ssm:DescribeParameters","ssm:ListDocuments"],
         "Resource":"*"}]}"#;

    // (why, the principal, what the rule says about both listings)
    let rows: Vec<(&str, Principal, Decided)> = vec![
        (
            "the account's own published credential, which holds no identity policy",
            Principal {
                access_key_id: ACCOUNT_KEY.to_string(),
                arn: format!("arn:aws:iam::{ACCOUNT}:root"),
            },
            Decided::Served,
        ),
        (
            "a session carrying no policy at all",
            assumed_role(&router, "listing-nopolicy", None).await,
            Decided::NoGrant,
        ),
        (
            "a session allowed every action of this service on every resource",
            assumed_role(&router, "listing-admin", Some(allow_every_resource)).await,
            Decided::Served,
        ),
        (
            "a session allowed them on the account-wide resource of this service",
            assumed_role(
                &router,
                "listing-account-wide",
                Some(&allow_the_account_wide_resource),
            )
            .await,
            Decided::Served,
        ),
        (
            "a session allowed them on one parameter's and one document's ARN",
            assumed_role(&router, "listing-scoped", Some(&allow_one_of_each)).await,
            Decided::NoGrant,
        ),
        (
            "a session allowed everything with an explicit deny of the listings",
            assumed_role(&router, "listing-denied", Some(deny_the_listings)).await,
            Decided::IdentityDeny,
        ),
    ];

    for (why, principal, decided) in &rows {
        for listing in listings() {
            let case = format!("{why}, {}", listing.case);
            let (status, body) = call_as(
                &router,
                &principal.access_key_id,
                REGION,
                listing.operation,
                &listing.body,
            )
            .await;
            if *decided == Decided::Served {
                assert_eq!(
                    status, 200,
                    "case {case:?}: expected the allowed caller's listing to be served, got \
                     {status} {body}"
                );
                continue;
            }
            assert_eq!(
                (status, error_code(&body).as_str()),
                (400, "AccessDeniedException"),
                "case {case:?}: expected the listing to be refused, got {status} {body}"
            );
            assert_eq!(
                error_message(&body),
                not_authorized(
                    &principal.arn,
                    &ssm_action(listing.operation),
                    &every_resource(),
                    *decided
                ),
                "case {case:?}: expected the refusal to name the account-wide resource, got \
                 {body}"
            );
            // A refused listing reports nothing at all: neither the record it would have
            // listed nor an empty page.
            assert!(
                !body.to_string().contains(PARAMETER) && !body.to_string().contains(DOCUMENT),
                "case {case:?}: expected the refusal to report no record, got {body}"
            );
        }
    }
}

/// RULE, the other half: the SAME resource-scoped statement that cannot allow a listing does
/// allow the calls that NAME the resources it covers — so the refusals above are the rule at
/// work and not a policy that was never in force.
#[tokio::test]
async fn the_scoped_statement_still_allows_the_calls_that_name_its_resources() {
    let router = emulator();
    seed(&router).await;
    let allow_one_of_each = format!(
        r#"{{"Version":"2012-10-17","Statement":[{{"Effect":"Allow",
        "Action":"ssm:*","Resource":["{}","{}"]}}]}}"#,
        parameter_arn(PARAMETER),
        document_arn(DOCUMENT)
    );
    let principal = assumed_role(&router, "listing-scoped-controls", Some(&allow_one_of_each)).await;

    // (case, the operation, the body that names one of the granted resources)
    let controls: Vec<(&str, &str, Value)> = vec![
        (
            "the parameter the statement names",
            "GetParameter",
            json!({ "Name": PARAMETER }),
        ),
        (
            "the document the statement names",
            "GetDocument",
            json!({ "Name": DOCUMENT }),
        ),
        (
            "the same document named by its ARN",
            "GetDocument",
            json!({ "Name": document_arn(DOCUMENT) }),
        ),
    ];
    for (case, operation, body) in controls {
        let (status, answered) =
            call_as(&router, &principal.access_key_id, REGION, operation, &body).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the statement to allow {operation}, got {status} {answered}"
        );
    }

    // ...and the listings it cannot cover are still refused for this very principal.
    for listing in listings() {
        let (status, answered) = call_as(
            &router,
            &principal.access_key_id,
            REGION,
            listing.operation,
            &listing.body,
        )
        .await;
        assert_eq!(
            (status, error_code(&answered).as_str()),
            (400, "AccessDeniedException"),
            "case {:?}: expected the scoped statement not to allow the listing, got {status} \
             {answered}",
            listing.case
        );
        assert_eq!(
            error_message(&answered),
            not_authorized(
                &principal.arn,
                &ssm_action(listing.operation),
                &every_resource(),
                Decided::NoGrant
            ),
            "case {:?}: expected the refusal to name the account-wide resource, got {answered}",
            listing.case
        );
    }
}
