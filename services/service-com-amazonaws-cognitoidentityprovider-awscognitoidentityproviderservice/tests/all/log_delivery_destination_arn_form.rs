// SPDX-License-Identifier: CC0-1.0

//! WHICH refusal a user pool's log delivery destination earns when the ARN it names could
//! not name a resource at all, over the wire, driven exactly as an SDK drives it.
//!
//! The rule under test: a destination ARN is an instruction to export to a named resource of
//! another service, so a value whose resource identifier is outside the published naming
//! rules for its kind names no resource under any provisioning — and
//! `SetLogDeliveryConfiguration` refuses it for the ARN itself, HTTP 400
//! `InvalidParameterException` with `Invalid ARN, please check the arn : <the submitted
//! ARN>`, before any owning service is asked anything. An ARN that DOES name a possible
//! resource keeps the other refusal: `Invalid destination in the input.` when the owning
//! service holds no such resource, and acceptance when it does.
//!
//! The identifier read here is the Amazon S3 BUCKET an `S3Configuration.BucketArn` names,
//! against Amazon S3's own published general-purpose bucket naming rules — the tree's one
//! reading of them (`service_common::s3_bucket_name`), whose constants this file names its
//! bounds from rather than transcribing them. `S3ArnType` admits a resource field of up to
//! 1024 characters (`smithy_query(query="shape",shape="S3ArnType")`), so every value below
//! is one the model's own constraints let through.
//!
//! The rows differ along what the rule generalises over: WHICH published rule the name
//! breaks (its length, in both directions and at both published bounds; its character set;
//! the character it begins with; two adjacent periods; the IP-address form; a reserved
//! prefix; a reserved suffix) and, for the rows that name a possible bucket, whether Amazon
//! S3 holds it. The recorded case — a bucket name of a thousand characters, inside the
//! ARN's own maximum — is one row of it.
//!
//! Every service is mounted on ONE shared engine, exactly as the assembled emulator mounts
//! them, so the bucket a row names is created through Amazon S3's own wire and resolved
//! through the same state Amazon S3 serves its own reads from. The harness is the one
//! `log_delivery_destinations.rs` builds for that.

use serde_json::json;
use service_common::s3_bucket_name::{MAX_BUCKET_NAME_CHARS, MIN_BUCKET_NAME_CHARS};

use crate::log_delivery_configuration::{error_code, error_message, pool, read_back};
use crate::log_delivery_destinations::{bucket_arn, given_bucket, router, set, user_auth_events};

/// The error every refusal below carries.
const INVALID_PARAMETER_EXCEPTION: &str = "InvalidParameterException";

/// What Amazon Cognito answers for a destination it could not resolve, which is the refusal
/// an ARN naming a POSSIBLE resource earns.
const INVALID_DESTINATION: &str = "Invalid destination in the input.";

/// A bucket Amazon S3 really holds, so one row can be accepted.
const HELD_BUCKET: &str = "cognito-arn-form-logs";

/// The sentence a destination ARN naming no possible resource earns, over the value the
/// request carried.
fn invalid_arn(arn: &str) -> String {
    format!("Invalid ARN, please check the arn : {arn}")
}

/// What the collection setting `BucketArn` to the ARN of the bucket `name` is.
fn to_bucket(name: &str) -> serde_json::Value {
    json!([user_auth_events(
        json!({ "S3Configuration": { "BucketArn": bucket_arn(name) } })
    )])
}

#[tokio::test]
async fn a_bucket_arn_naming_no_possible_bucket_is_refused_for_the_arn() {
    let router = router();
    given_bucket(&router, HELD_BUCKET).await;
    // A Plus pool, so the feature plan includes the event source every row configures and
    // what each row turns on is the destination ARN alone.
    let user_pool_id = pool(&router, "a Plus pool", Some("PLUS")).await;

    // The name a row submits is built from the published bounds rather than from a
    // transcribed number, so a bound restated upstream cannot leave this file asserting the
    // old one. Long names are what the recorded case carries: the ARN's own maximum admits
    // a resource field far longer than any bucket name.
    let far_past_the_maximum = "b".repeat(1_011);
    let past_the_maximum = "b".repeat(MAX_BUCKET_NAME_CHARS + 1);
    let under_the_minimum = "b".repeat(MIN_BUCKET_NAME_CHARS - 1);
    let at_the_maximum = "b".repeat(MAX_BUCKET_NAME_CHARS);
    let at_the_minimum = "b".repeat(MIN_BUCKET_NAME_CHARS);

    // (case, the bucket name the ARN carries, whether it is a name Amazon S3 could hold)
    let rows: Vec<(&str, &str, bool)> = vec![
        (
            "a name of a thousand characters, inside the ARN's own maximum",
            &far_past_the_maximum,
            false,
        ),
        (
            "a name one character past the published maximum",
            &past_the_maximum,
            false,
        ),
        (
            "a name one character under the published minimum",
            &under_the_minimum,
            false,
        ),
        ("a name carrying upper case", "Cognito-Logs", false),
        ("a name carrying an underscore", "cognito_logs", false),
        ("a name beginning with a hyphen", "-cognito-logs", false),
        ("a name with two adjacent periods", "cognito..logs", false),
        ("a name formatted as an IP address", "192.168.5.4", false),
        ("a name carrying a reserved prefix", "xn--cognito-logs", false),
        ("a name carrying a reserved suffix", "cognito-s3alias", false),
        (
            "a name of exactly the published maximum, which nothing holds",
            &at_the_maximum,
            true,
        ),
        (
            "a name of exactly the published minimum, which nothing holds",
            &at_the_minimum,
            true,
        ),
        (
            "a name Amazon S3 does not hold, in every published rule",
            "cognito-never-created-logs",
            true,
        ),
    ];

    for (case, name, could_hold) in rows {
        let configurations = to_bucket(name);
        let (status, payload) = set(&router, &user_pool_id, &configurations).await;
        assert_eq!(
            (status, error_code(&payload)),
            (400, INVALID_PARAMETER_EXCEPTION),
            "case {case:?}: expected a 400 {INVALID_PARAMETER_EXCEPTION}, got {status} \
             with {payload}"
        );
        let message = error_message(&payload);
        let expected = if could_hold {
            INVALID_DESTINATION.to_string()
        } else {
            invalid_arn(&bucket_arn(name))
        };
        assert_eq!(
            message, expected,
            "case {case:?}: expected {expected:?}, got {message:?}"
        );
        // Judged before anything is written, so a refused set leaves the pool with the
        // collection it had.
        let configuration = read_back(&router, case, &user_pool_id).await;
        assert_eq!(
            configuration,
            json!({ "UserPoolId": user_pool_id, "LogConfigurations": [] }),
            "case {case:?}: the refused set must store nothing, got {configuration}"
        );
    }
}

#[tokio::test]
async fn a_bucket_arn_naming_a_bucket_amazon_s3_holds_is_accepted() {
    let router = router();
    given_bucket(&router, HELD_BUCKET).await;
    let user_pool_id = pool(&router, "a Plus pool", Some("PLUS")).await;

    // The other end of the rule: the same member, the same request shape, and a name that is
    // both a possible bucket and one Amazon S3 holds, so nothing refuses it.
    let configurations = to_bucket(HELD_BUCKET);
    let (status, payload) = set(&router, &user_pool_id, &configurations).await;
    assert_eq!(
        status, 200,
        "a bucket Amazon S3 holds is a destination, got {status} with {payload}"
    );
    let configuration = read_back(&router, "the accepted bucket", &user_pool_id).await;
    assert_eq!(
        configuration,
        json!({ "UserPoolId": user_pool_id, "LogConfigurations": configurations }),
        "the accepted collection must be the one the pool reports, got {configuration}"
    );
}
