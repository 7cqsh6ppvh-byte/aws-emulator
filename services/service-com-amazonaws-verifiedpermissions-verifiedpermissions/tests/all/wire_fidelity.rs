// SPDX-License-Identifier: CC0-1.0

//! End-to-end suite for the two WIRE-FIDELITY rules this fix introduces, each
//! asserted over a SET of inputs rather than one case:
//!
//! 1. A minted policy-store-alias ARN names the region the request was signed
//!    for in `ResourceArn`'s third colon-separated field, and the ARN a create
//!    PERSISTED is what every later read serves. The region it names is a region
//!    LABEL and nothing else, so the ARN stays inside `ResourceArn`'s own
//!    `@length` whatever text the credential scope carried — asserted over a
//!    written table of region forms AND over DRAWN scope text, since that last
//!    part is an invariant over header text of any length and any characters.
//! 2. `ResourceNotFoundException` reports, in `resourceType`, the KIND of
//!    resource the unresolved reference named, and in `resourceId` that
//!    resource's own id — the reference with its `<resource-path>/` prefix
//!    removed. The row set is every identifier member that accepts such a path.
//!
//! The third rule this change carries — a `@timestampFormat("date-time")` member
//! is an RFC 3339 string on the wire — is pinned by
//! `tests/all/date_time_wire_format.rs`, which owns it for every member of every
//! shape, so it is not repeated here.
//!
//! Every assertion goes over the wire through the same `MultiServiceRouter` the
//! emulator binary serves, so a value is only visible to a later request if it
//! really reached state.

use serde_json::{json, Value};

use service_com_amazonaws_verifiedpermissions_verifiedpermissions::state::is_region_shaped;

// The wire harness is shared with every other suite in this crate, including the
// region-varying caller one of this suite's rules needs.
use super::harness::{
    call_in, error_code, ok_in, router, store_with_validation_off_in, user_pool_arn,
};

/// The prefix every policy store alias name carries, from
/// `CreatePolicyStoreAliasInput$aliasName`'s model documentation: "The alias name
/// must always be prefixed with `policy-store-alias/`."
const ALIAS_PREFIX: &str = "policy-store-alias/";

/// The resource-path prefix a `policyId` member carries when it names a policy by
/// name instead of by id.
const POLICY_NAME_PREFIX: &str = "name/";

/// `DEFAULT_REGION` in `src/state.rs`: the region a minted ARN names when the
/// request carries no AWS-shaped SigV4 credential scope.
const DEFAULT_REGION: &str = "us-east-1";

/// The canonical emulator account id (`emulator_server::EMULATOR_ACCOUNT_ID`).
const ACCOUNT_ID: &str = "000000000000";

/// A Cedar policy that parses, for the rows that need a real policy.
const STATEMENT: &str = "permit(principal == User::\"alice\", action == Action::\"view\", \
                         resource == Photo::\"vacation\");";

// The signing region is the only thing that varies between rows of the ARN table
// below, which is what makes that table a test of the rule rather than of one
// recorded region. The region-varying caller is the shared harness's
// [`super::harness::call_in`] — an empty region there sends no `authorization`
// header at all — so this suite shapes no request of its own.

// ---------------------------------------------------------------------------
// 1. A minted alias ARN names the signing region
// ---------------------------------------------------------------------------

/// A policy-store-alias ARN carries the region the request was signed for, and
/// the stored ARN is what a later read serves whatever region that read is signed
/// for.
///
/// The rows differ along the SIGNING REGION: each AWS partition's shape
/// (`us-`/`eu-`/`ap-`/`cn-`/`us-gov-`), a three-word region, and the two cases
/// that name no usable region — an unsigned request and a scope whose region is
/// not AWS-shaped — which fall back to `DEFAULT_REGION`. Regions are the public
/// AWS region-code form `<partition>-<area>[-<area>]-<number>`.
#[tokio::test]
async fn an_alias_arn_names_the_region_the_request_was_signed_for() {
    // (case, the region in the credential scope, the region the ARN must name)
    let rows: &[(&str, &str, &str)] = &[
        ("us-east-1", "us-east-1", "us-east-1"),
        ("us-west-2", "us-west-2", "us-west-2"),
        ("eu-central-1", "eu-central-1", "eu-central-1"),
        ("three-word region", "ap-southeast-3", "ap-southeast-3"),
        // The PARTITION field stays `aws` for every row, because
        // `engine::emulator_arn` fixes it (`vendor/` is read-only here) — real
        // AWS would say `aws-cn` / `aws-us-gov` for these two. What these rows
        // assert is the REGION field, which is what this fix owns.
        ("china partition", "cn-north-1", "cn-north-1"),
        ("govcloud partition", "us-gov-west-1", "us-gov-west-1"),
        ("unsigned request", "", DEFAULT_REGION),
        ("scope region not AWS-shaped", "not a region", DEFAULT_REGION),
    ];

    for (case, signed_for, expected_region) in rows {
        let router = router();
        let store_id = store_with_validation_off_in(&router, signed_for).await;
        let alias_name = format!("{ALIAS_PREFIX}regional");
        let expected_arn =
            format!("arn:aws:verifiedpermissions:{expected_region}:{ACCOUNT_ID}:{alias_name}");

        let created = ok_in(
            &router,
            signed_for,
            "CreatePolicyStoreAlias",
            &json!({ "aliasName": alias_name, "policyStoreId": store_id }),
        )
        .await;
        let arn = created["aliasArn"].as_str().unwrap_or_default();
        assert_eq!(
            arn, expected_arn,
            "case {case:?}: expected the alias ARN to name {expected_region}, got {created}"
        );
        // `ResourceArn`'s pattern is `^arn:[^:]*:[^:]*:[^:]*:[^:]*:.*$`, whose
        // third colon-separated field after `arn` is the region: it must not be
        // the empty segment a region-less ARN leaves there.
        let fields: Vec<&str> = arn.splitn(6, ':').collect();
        assert_eq!(
            fields.len(),
            6,
            "case {case:?}: the ARN must have the six fields ResourceArn models, got {arn:?}"
        );
        assert_eq!(
            fields[3], *expected_region,
            "case {case:?}: ResourceArn field 3 is the region, got {arn:?}"
        );
        assert_eq!(
            fields[4], ACCOUNT_ID,
            "case {case:?}: ResourceArn field 4 is the account, got {arn:?}"
        );

        // Reading the alias back serves the PERSISTED ARN, so the ARN is not
        // rebuilt per reader. The readers here are the request forms that address
        // the alias's OWN region — the scope it was created under, and that
        // region named explicitly, which are the same region whenever the create
        // fell back to `DEFAULT_REGION`.
        for reader_region in ["", signed_for, expected_region] {
            // An unsigned read addresses `DEFAULT_REGION`, so it reaches this
            // alias only when that is the region the alias was created in; the
            // other two forms both address the alias's own region.
            if reader_region.is_empty() && *expected_region != DEFAULT_REGION {
                continue;
            }
            let read = ok_in(
                &router,
                reader_region,
                "GetPolicyStoreAlias",
                &json!({ "aliasName": alias_name }),
            )
            .await;
            assert_eq!(
                read["aliasArn"].as_str().unwrap_or_default(),
                expected_arn,
                "case {case:?} read in {reader_region:?}: the stored ARN must be served, \
                 got {read}"
            );
        }

        // An alias name is unique within an account AND Region, so the alias
        // belongs to the region it was created in: a read addressed to any OTHER
        // region holds no alias of that name. See
        // `tests/all/alias_region_scope.rs` for the whole rule.
        let foreign_region = if *expected_region == "eu-west-1" {
            "ap-northeast-1"
        } else {
            "eu-west-1"
        };
        let (status, body) = call_in(
            &router,
            foreign_region,
            "GetPolicyStoreAlias",
            &json!({ "aliasName": alias_name }),
        )
        .await;
        assert_eq!(
            status, 404,
            "case {case:?} read in {foreign_region:?}: an alias of another region must not \
             resolve, got {status} {body}"
        );
    }
}

/// `ResourceArn`'s `@length` maximum, the bound every alias-ARN member of this
/// service carries (`CreatePolicyStoreAliasOutput$aliasArn`,
/// `GetPolicyStoreAliasOutput$aliasArn`, `PolicyStoreAliasItem$aliasArn`), from
/// `smithy_query(query="shape", shape="ResourceArn")`.
const RESOURCE_ARN_MAX_LENGTH: usize = 2500;

/// `Alias`'s `@length` maximum, the longest alias name a create may carry, from
/// `smithy_query(query="operation", operation="CreatePolicyStoreAlias")`.
const ALIAS_MAX_LENGTH: usize = 150;

/// A value of exactly `length` characters carrying an AWS region code's form: two
/// lowercase word groups closed by the region's number. Used for the rows that sit
/// on the region-label length bound, one character past it, and far past it.
fn region_shaped_value_of_length(length: usize) -> String {
    let filler = length - "us-".len() - "-1".len();
    format!("us-{}-1", "a".repeat(filler))
}

/// An alias name of exactly `ALIAS_MAX_LENGTH` characters, carrying the documented
/// prefix: the longest resource segment a minted alias ARN can carry, which is the
/// worst case for that ARN's own length.
fn longest_alias_name() -> String {
    let name = format!(
        "{ALIAS_PREFIX}{}",
        "a".repeat(ALIAS_MAX_LENGTH - ALIAS_PREFIX.len())
    );
    assert_eq!(
        name.len(),
        ALIAS_MAX_LENGTH,
        "the longest alias name must be Alias's own maximum, got {}",
        name.len()
    );
    name
}

/// A minted alias ARN names a REGION — the one the request was signed for when the
/// credential scope carries a region's label, and `DEFAULT_REGION` otherwise — so it
/// stays inside `ResourceArn`'s `@length`, whatever text the scope carried.
///
/// The rows differ along the FORM of the signed region (word groups, case, where a
/// digit sits, whether a number closes it) and along its LENGTH: on the label bound
/// the service holds a region to, one character past it, and far past it — the class
/// a credential scope of a few thousand shape-conforming characters belongs to. Each
/// row is driven with the longest alias name the model admits, which is the worst
/// case for the ARN's own length.
///
/// Whether a row's region is honoured is COMPUTED from the service's own predicate
/// rather than written per row, so retuning what counts as a region retunes the
/// table instead of leaving it asserting a stale split.
#[tokio::test]
async fn a_minted_alias_arn_is_bounded_whatever_region_the_request_was_signed_for() {
    // (case, the region in the credential scope)
    let signed: Vec<(&str, String)> = vec![
        ("a commercial region", "us-west-2".to_string()),
        ("a three-word region", "ap-southeast-3".to_string()),
        ("a govcloud region", "us-gov-west-1".to_string()),
        (
            "a region exactly on the label length bound",
            region_shaped_value_of_length(service_common::arn::MAX_REGION_LENGTH),
        ),
        (
            "one character past the label length bound",
            region_shaped_value_of_length(service_common::arn::MAX_REGION_LENGTH + 1),
        ),
        (
            "a region-shaped value longer than ResourceArn's own maximum",
            region_shaped_value_of_length(RESOURCE_ARN_MAX_LENGTH + 100),
        ),
        ("upper case", "US-WEST-2".to_string()),
        ("no closing number", "us-west-two".to_string()),
        ("a digit inside a word group", "us-we5t-2".to_string()),
    ];

    let rows: Vec<(String, String, String)> = signed
        .into_iter()
        .map(|(case, signed_for)| {
            let minted_in = if is_region_shaped(&signed_for) {
                signed_for.clone()
            } else {
                DEFAULT_REGION.to_string()
            };
            (format!("signed for {case}"), signed_for, minted_in)
        })
        .collect();

    // The table must really span both sides of the rule, so it cannot drift into
    // testing only the scopes that pass straight through.
    let honoured = rows
        .iter()
        .filter(|(_, signed_for, minted_in)| signed_for == minted_in)
        .count();
    assert!(
        honoured >= 3 && rows.len() - honoured >= 3,
        "the table must span both regions a minted ARN may name and values that are \
         none, got {honoured} of {} rows",
        rows.len()
    );

    let alias_name = longest_alias_name();
    for (case, signed_for, expected_region) in &rows {
        let router = router();
        let store_id = store_with_validation_off_in(&router, signed_for).await;
        let expected_arn =
            format!("arn:aws:verifiedpermissions:{expected_region}:{ACCOUNT_ID}:{alias_name}");

        let created = ok_in(
            &router,
            signed_for,
            "CreatePolicyStoreAlias",
            &json!({ "aliasName": alias_name, "policyStoreId": store_id }),
        )
        .await;
        let arn = created["aliasArn"].as_str().unwrap_or_default().to_string();
        assert_eq!(
            arn, expected_arn,
            "case {case:?}: expected the alias ARN to name {expected_region:?}, got {created}"
        );

        // Every ARN this service serves an alias under is a `ResourceArn`: six
        // colon-separated fields, whose third after `arn` is a region, and at most
        // `ResourceArn`'s own maximum in length.
        let fields: Vec<&str> = arn.splitn(6, ':').collect();
        assert_eq!(
            fields.len(),
            6,
            "case {case:?}: the ARN must have the six fields ResourceArn models, got {arn:?}"
        );
        assert!(
            is_region_shaped(fields[3]),
            "case {case:?}: ResourceArn field 3 must be a region, got {:?}",
            fields[3]
        );
        assert!(
            (1..=RESOURCE_ARN_MAX_LENGTH).contains(&arn.len()),
            "case {case:?}: the ARN must fit ResourceArn's length of 1..={RESOURCE_ARN_MAX_LENGTH}, \
             got {} characters",
            arn.len()
        );

        // The ARN the create PERSISTED is what every later read serves, so the bound
        // is not confined to the create's own response.
        let read = ok_in(
            &router,
            signed_for,
            "GetPolicyStoreAlias",
            &json!({ "aliasName": alias_name }),
        )
        .await;
        assert_eq!(
            read["aliasArn"].as_str().unwrap_or_default(),
            expected_arn,
            "case {case:?}: the stored ARN must be served by the read, got {read}"
        );

        let listed = ok_in(&router, signed_for, "ListPolicyStoreAliases", &json!({})).await;
        let listed_arns: Vec<&str> = listed["policyStoreAliases"]
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .map(|item| item["aliasArn"].as_str().unwrap_or_default())
                    .collect()
            })
            .unwrap_or_default();
        assert_eq!(
            listed_arns,
            vec![expected_arn.as_str()],
            "case {case:?}: the listing must report the stored ARN, got {listed}"
        );
    }
}

/// The seed the credential-scope regions below are drawn with: 32 bytes, fixed so a
/// drawn case is reproducible, and named by every assertion over a drawn case.
const DRAWN_SEED: &str = "verifiedpermissions-alias-arns-1";

/// How many drawn credential scopes the invariant is checked over. Bounded, because
/// each case drives three requests over the wire.
const DRAWN_REGION_CASES: usize = 48;

/// Characters a credential scope's region field carries on the wire: the ones an AWS
/// region code is made of (`[a-z0-9-]`, the grammar
/// [`service_common::arn::region_label`] states), and the ones that are no part of a
/// region label and would re-shape an ARN if they reached it — `:` closes a field and
/// `/` opens a resource path.
const DRAWN_REGION_CHARACTERS: &[char] =
    &['a', 'z', '0', '9', '-', 'A', 'Z', '_', '.', ' ', '/', ':'];

/// The credential-scope regions the invariant is drawn over: region-SHAPED values
/// around the length a region label is held to, region-shaped values far past it, and
/// free text over [`DRAWN_REGION_CHARACTERS`] of any length — which is all a
/// credential scope's region really is. Every arm reaches lengths past
/// `ResourceArn`'s own maximum, so a drawn case can only stay inside that bound if the
/// SERVICE decides the region the ARN names rather than the header.
fn drawn_region_strategy() -> impl proptest::strategy::Strategy<Value = String> {
    use proptest::strategy::Strategy;

    // `region_shaped_value_of_length` needs room for `us-`, one filler character and
    // `-1`.
    let shortest_shaped = "us-a-1".len();
    let label_bound = service_common::arn::MAX_REGION_LENGTH;
    let near_the_bound =
        (shortest_shaped..=label_bound + 4).prop_map(region_shaped_value_of_length);
    let past_the_bound =
        (label_bound + 1..=RESOURCE_ARN_MAX_LENGTH + 500).prop_map(region_shaped_value_of_length);
    let free_text = proptest::collection::vec(
        proptest::sample::select(DRAWN_REGION_CHARACTERS),
        1..=RESOURCE_ARN_MAX_LENGTH + 500,
    )
    .prop_map(|characters| characters.into_iter().collect::<String>());
    proptest::prop_oneof![near_the_bound, past_the_bound, free_text]
}

/// `count` regions from [`drawn_region_strategy`], drawn with [`DRAWN_SEED`]. Nothing
/// is written to disk: failure persistence is off and the drawn values are values.
fn drawn_regions(count: usize) -> Vec<String> {
    use proptest::strategy::{Strategy, ValueTree};
    use proptest::test_runner::{Config, RngAlgorithm, TestRng, TestRunner};

    assert_eq!(
        DRAWN_SEED.len(),
        32,
        "the generator's seed is 32 bytes, got {}",
        DRAWN_SEED.len()
    );
    let mut runner = TestRunner::new_with_rng(
        Config {
            cases: count as u32,
            failure_persistence: None,
            ..Config::default()
        },
        TestRng::from_seed(RngAlgorithm::ChaCha, DRAWN_SEED.as_bytes()),
    );
    let strategy = drawn_region_strategy();
    (0..count)
        .map(|case| {
            strategy
                .new_tree(&mut runner)
                .unwrap_or_else(|error| {
                    panic!("seed {DRAWN_SEED:?}: case {case} could not be drawn: {error}")
                })
                .current()
        })
        .collect()
}

/// How a drawn case reads in an assertion: the seed it was drawn with, the length of
/// the region text and its leading characters, so the case is reproducible and told
/// from its neighbours without printing a few thousand characters.
fn described(region: &str) -> String {
    let head: String = region.chars().take(24).collect();
    format!(
        "seed {DRAWN_SEED:?}, credential scope region of {} characters starting {head:?}",
        region.len()
    )
}

/// Whatever text a credential scope's region field carries, the region a minted alias
/// ARN names is a region LABEL the service decided — the signed one when that text has
/// a region's form and label grammar, `DEFAULT_REGION` otherwise — so the ARN keeps the
/// six fields `ResourceArn` models and stays inside its `@length`.
///
/// The inputs are DRAWN rather than listed ([`drawn_region_strategy`]): the rule is an
/// invariant over header text of any length and any characters, and no written row set
/// spans that. Each case is driven with the longest alias name the model admits, which
/// is the worst case for the ARN's own length.
#[tokio::test]
async fn every_drawn_credential_scope_mints_a_bounded_regional_alias_arn() {
    let drawn = drawn_regions(DRAWN_REGION_CASES);
    // The drawn set must really span both sides of the rule, so the invariant is not
    // checked only over scopes the service refuses to read a region out of.
    let honoured = drawn
        .iter()
        .filter(|region| is_region_shaped(region))
        .count();
    assert!(
        honoured >= 3 && drawn.len() - honoured >= 3,
        "seed {DRAWN_SEED:?}: the drawn set must span both scopes a minted ARN may name \
         and scopes that name no region, got {honoured} of {} cases",
        drawn.len()
    );

    let alias_name = longest_alias_name();
    for signed_for in &drawn {
        let case = described(signed_for);
        let expected_region = if is_region_shaped(signed_for) {
            signed_for.as_str()
        } else {
            DEFAULT_REGION
        };
        let expected_arn =
            format!("arn:aws:verifiedpermissions:{expected_region}:{ACCOUNT_ID}:{alias_name}");

        let router = router();
        let store_id = store_with_validation_off_in(&router, signed_for).await;
        let created = ok_in(
            &router,
            signed_for,
            "CreatePolicyStoreAlias",
            &json!({ "aliasName": alias_name, "policyStoreId": store_id }),
        )
        .await;
        let arn = created["aliasArn"].as_str().unwrap_or_default().to_string();
        assert_eq!(
            arn, expected_arn,
            "case {case}: expected the alias ARN to name {:?}, got an ARN of {} characters: {arn:?}",
            expected_region,
            arn.len()
        );

        let fields: Vec<&str> = arn.splitn(6, ':').collect();
        assert_eq!(
            fields.len(),
            6,
            "case {case}: the ARN must have the six fields ResourceArn models, got {arn:?}"
        );
        assert!(
            service_common::arn::region_label(fields[3]).is_some() && is_region_shaped(fields[3]),
            "case {case}: ResourceArn field 3 must be a region label, got {:?}",
            fields[3]
        );
        assert!(
            (1..=RESOURCE_ARN_MAX_LENGTH).contains(&arn.len()),
            "case {case}: the ARN must fit ResourceArn's length of 1..={RESOURCE_ARN_MAX_LENGTH}, \
             got {} characters",
            arn.len()
        );

        // The ARN the create PERSISTED is what the read serves, so the bound holds for
        // every later caller too and not just for the create's own response.
        let read = ok_in(
            &router,
            signed_for,
            "GetPolicyStoreAlias",
            &json!({ "aliasName": alias_name }),
        )
        .await;
        assert_eq!(
            read["aliasArn"].as_str().unwrap_or_default(),
            expected_arn,
            "case {case}: the stored ARN must be served by the read, got {read}"
        );
    }
}

// ---------------------------------------------------------------------------
// 2. A not-found error names the resource the reference named
// ---------------------------------------------------------------------------

/// Which resource an unresolved identifier reference is reported as missing: the
/// kind the reference's resource path named, and that resource's own id.
///
/// The rows differ along the IDENTIFIER MEMBER and the FORM the reference takes:
/// a `policyStoreId` as a bare store id and as `policy-store-alias/<name>`, an
/// `aliasName` carrying its documented prefix, and a `policyId` as a bare
/// id and as `name/<policyName>` — across every implemented operation that takes
/// one. The alias rows also cover a reference whose alias EXISTS but is
/// `PendingDeletion`, which the model says must fail as not-found.
///
/// An `aliasName` WITHOUT that prefix is not a row here: it names no resource to
/// report as missing, so it is refused as a malformed member instead — see
/// `tests/all/alias_name_prefix.rs`.
#[tokio::test]
async fn a_not_found_error_names_the_referenced_resource_and_its_bare_id() {
    let router = router();
    let region = DEFAULT_REGION;
    let store_id = store_with_validation_off_in(&router, region).await;

    // An alias that exists but pends deletion: a reference to it must fail, and
    // the failure still names the alias by its bare name.
    let pending_suffix = "pending/deletion";
    let pending_alias = format!("{ALIAS_PREFIX}{pending_suffix}");
    ok_in(
        &router,
        region,
        "CreatePolicyStoreAlias",
        &json!({ "aliasName": pending_alias, "policyStoreId": store_id }),
    )
    .await;
    ok_in(
        &router,
        region,
        "DeletePolicyStoreAlias",
        &json!({ "aliasName": pending_alias }),
    )
    .await;

    let absent_alias = format!("{ALIAS_PREFIX}never-created");
    let authorize = |reference: &str| {
        json!({
            "policyStoreId": reference,
            "principal": { "entityType": "User", "entityId": "alice" },
            "action": { "actionType": "Action", "actionId": "view" },
            "resource": { "entityType": "Photo", "entityId": "vacation" },
        })
    };
    let create_policy = |reference: &str| {
        json!({
            "policyStoreId": reference,
            "definition": { "static": { "statement": STATEMENT } },
        })
    };
    let put_schema = |reference: &str| {
        json!({
            "policyStoreId": reference,
            "definition": { "cedarJson": "{}" },
        })
    };

    // (case, operation, request, expected resourceType, expected resourceId)
    let rows: &[(&str, &str, Value, &str, String)] = &[
        // A `policyStoreId` naming an alias reports the ALIAS, by its bare name.
        (
            "GetPolicyStore, absent alias reference",
            "GetPolicyStore",
            json!({ "policyStoreId": absent_alias }),
            "POLICY_STORE_ALIAS",
            "never-created".to_string(),
        ),
        (
            "GetPolicyStore, alias pending deletion",
            "GetPolicyStore",
            json!({ "policyStoreId": pending_alias }),
            "POLICY_STORE_ALIAS",
            pending_suffix.to_string(),
        ),
        // The same member naming a store id reports the STORE, id unchanged.
        (
            "GetPolicyStore, absent store id",
            "GetPolicyStore",
            json!({ "policyStoreId": "PSabsent" }),
            "POLICY_STORE",
            "PSabsent".to_string(),
        ),
        (
            "GetPolicy, absent alias reference",
            "GetPolicy",
            json!({ "policyStoreId": absent_alias, "policyId": "SPabsent" }),
            "POLICY_STORE_ALIAS",
            "never-created".to_string(),
        ),
        (
            "DeletePolicy, absent alias reference",
            "DeletePolicy",
            json!({ "policyStoreId": absent_alias, "policyId": "SPabsent" }),
            "POLICY_STORE_ALIAS",
            "never-created".to_string(),
        ),
        (
            "ListPolicies, absent alias reference",
            "ListPolicies",
            json!({ "policyStoreId": absent_alias }),
            "POLICY_STORE_ALIAS",
            "never-created".to_string(),
        ),
        (
            "GetSchema, absent alias reference",
            "GetSchema",
            json!({ "policyStoreId": absent_alias }),
            "POLICY_STORE_ALIAS",
            "never-created".to_string(),
        ),
        (
            "PutSchema, absent alias reference",
            "PutSchema",
            put_schema(&absent_alias),
            "POLICY_STORE_ALIAS",
            "never-created".to_string(),
        ),
        (
            "CreatePolicy, absent alias reference",
            "CreatePolicy",
            create_policy(&absent_alias),
            "POLICY_STORE_ALIAS",
            "never-created".to_string(),
        ),
        (
            "IsAuthorized, absent alias reference",
            "IsAuthorized",
            authorize(&absent_alias),
            "POLICY_STORE_ALIAS",
            "never-created".to_string(),
        ),
        (
            "GetIdentitySource, absent alias reference",
            "GetIdentitySource",
            json!({ "policyStoreId": absent_alias, "identitySourceId": "ISabsent" }),
            "POLICY_STORE_ALIAS",
            "never-created".to_string(),
        ),
        (
            "CreateIdentitySource, absent alias reference",
            "CreateIdentitySource",
            json!({
                "policyStoreId": absent_alias,
                "configuration": {
                    // A pool id names the region the pool was created in, which
                    // is what `state::resolve_user_pool_arn` requires.
                    "cognitoUserPoolConfiguration": {
                        "userPoolArn": user_pool_arn(
                            DEFAULT_REGION,
                            &format!("{DEFAULT_REGION}_1a2b3c4d5"),
                        )
                    }
                },
            }),
            "POLICY_STORE_ALIAS",
            "never-created".to_string(),
        ),
        // An `aliasName` always names an alias; its id drops the prefix.
        (
            "GetPolicyStoreAlias, prefixed name",
            "GetPolicyStoreAlias",
            json!({ "aliasName": absent_alias }),
            "POLICY_STORE_ALIAS",
            "never-created".to_string(),
        ),
        (
            "GetPolicyStoreAlias, name with nested separators",
            "GetPolicyStoreAlias",
            json!({ "aliasName": format!("{ALIAS_PREFIX}eu/prod/photos") }),
            "POLICY_STORE_ALIAS",
            "eu/prod/photos".to_string(),
        ),
        // A `policyId` names a policy either way; a `name/` reference drops it.
        (
            "GetPolicy, absent policy id",
            "GetPolicy",
            json!({ "policyStoreId": store_id, "policyId": "SPabsent" }),
            "POLICY",
            "SPabsent".to_string(),
        ),
        (
            "GetPolicy, absent policy name reference",
            "GetPolicy",
            json!({ "policyStoreId": store_id, "policyId": format!("{POLICY_NAME_PREFIX}absent") }),
            "POLICY",
            "absent".to_string(),
        ),
        // `DeletePolicy` answers the documented idempotent 200 for a policy
        // reference that resolves to nothing, so the reference it reports as
        // missing is the STORE — by id here, by alias above.
        (
            "DeletePolicy, absent store id with a name/ policy reference",
            "DeletePolicy",
            json!({ "policyStoreId": "PSabsent", "policyId": format!("{POLICY_NAME_PREFIX}gone") }),
            "POLICY_STORE",
            "PSabsent".to_string(),
        ),
    ];

    for (case, operation, request, resource_type, resource_id) in rows {
        let (status, body) = call_in(&router, region, operation, request).await;
        assert_eq!(
            status, 404,
            "case {case:?}: expected 404, got {status} {body}"
        );
        assert_eq!(
            error_code(&body),
            "ResourceNotFoundException",
            "case {case:?}: unexpected error code, got {body}"
        );
        assert_eq!(
            (
                body["resourceType"].as_str().unwrap_or_default(),
                body["resourceId"].as_str().unwrap_or_default(),
            ),
            (*resource_type, resource_id.as_str()),
            "case {case:?}: the error must name the referenced resource, got {body}"
        );
    }
}
