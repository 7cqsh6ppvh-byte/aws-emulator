// SPDX-License-Identifier: CC0-1.0

//! How Patch Manager NAMES a patch baseline and what it accepts as a name for one, end to
//! end: the grammar every `baselineId` parameter is held to, the identity a delete answers
//! with, the compliance status every baseline carries, the name a patch-group listing's
//! prefix filter narrows on, and the vocabulary a catalogue read's filter key is held to.
//!
//! Every case goes through the front door a client uses — the shared harness in
//! `all/parameter_store.rs` ([`router`], [`call_in_region`], [`error_code`],
//! [`error_message`]) dispatches `POST /` with `X-Amz-Target: AmazonSSM.<Operation>` through
//! the multi-service router. Nothing reaches into the state struct, so a response that is not
//! computed from persisted state cannot pass: every read follows a write.
//!
//! The rules under test, each as a table whose rows differ along what the rule generalises
//! over:
//!
//! 1. A `baselineId` a request carries has to be one of the two FORMS Patch Manager names a
//!    baseline by — the id it mints (`pb-` and seventeen lowercase hexadecimal digits) or an
//!    ARN — and the whole value has to be one of them; a value outside that grammar is
//!    refused before anything is resolved, with the expression the service publishes quoted.
//!    The rows differ along the way a value misses the grammar and along which operation
//!    carries the member.
//! 2. A delete answers the `BaselineId` the request handed over, in the spelling it handed it
//!    over in. The rows differ along that spelling and along whether a baseline was held
//!    under it at all.
//! 3. A baseline carries the available-security-updates compliance status the write that
//!    persisted it specified, and the one Patch Manager assigns of its own accord where that
//!    write specified none and the baseline is of the operating system the preference is
//!    supported for. The rows differ along which write set it, along which value, along the
//!    operating system, and along the write that clears it.
//! 4. A patch-group listing's `NAME_PREFIX` filter selects on the name of the thing the
//!    listing enumerates — the patch GROUP — while `OPERATING_SYSTEM` selects on the
//!    baseline the group resolves to. The rows differ along which name a prefix is of.
//! 5. A catalogue read's filter key is held to the patch-property vocabulary Patch Manager
//!    accepts, whatever the key's length, and a key outside it is refused with the sentence
//!    that names the whole vocabulary. The rows differ along the key's length and along the
//!    way it misses.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::parameter_store::{call_in_region, error_code, error_message, router, ACCOUNT, REGION};

/// A second endpoint, so a case can name a baseline of one Region through another's.
const OTHER_REGION: &str = "eu-central-1";

/// The expression Patch Manager publishes for the `baselineId` of a patch-baseline
/// operation: the id it mints for a baseline, or an ARN.
///
/// RECORDED BEHAVIOUR (corpus `simparity-wire-aws-v1`, fixture
/// `ssm-patch-baseline-delete-id-charset-grammar`): a `baselineId` outside it is refused with
/// this text quoted, the whole-value pair included — which is NOT the expression the model
/// declares for the member (`smithy_query(query="shape", shape="BaselineId")`:
/// `^[a-zA-Z0-9_\-:/]{20,128}$`). Spelled out here rather than read from the crate, so the
/// grammar itself is what the assertions check.
const BASELINE_ID_EXPRESSION: &str = "^(pb-[0-9a-f]{17})|(arn.*)$";

/// The two published bounds of `BaselineId`'s length (`smithy_query(query="shape",
/// shape="BaselineId")`: `length 20..128`), which a clause states beside the grammar for a
/// value that also falls outside them.
const BASELINE_ID_MIN: usize = 20;
const BASELINE_ID_MAX: usize = 128;

/// One of the two `PatchComplianceStatus` values a write may assign the security patches
/// that are available but were not approved (`smithy_query(query="shape",
/// shape="PatchComplianceStatus")`: `COMPLIANT` | `NON_COMPLIANT`), and the one Patch Manager
/// assigns of its own accord for a baseline of the operating system the preference is
/// supported for — "Supported for Windows Server managed nodes only"
/// (`smithy_query(query="doc", shape="CreatePatchBaselineRequest",
/// member="AvailableSecurityUpdatesComplianceStatus")`).
const NON_COMPLIANT_SECURITY_UPDATES_STATUS: &str = "NON_COMPLIANT";

/// The other one, which a write may choose instead.
const COMPLIANT_SECURITY_UPDATES_STATUS: &str = "COMPLIANT";

/// A patch id a create names among its approved patches, so a baseline satisfies "Approved
/// Patches and Approval Rule, at least one must be non empty" without a case having to pick
/// filter criteria its operating system accepts.
const APPROVED_PATCH: &str = "KB2032276";

/// The ARN of the patch baseline `baseline_id` names in `region`, the form Patch Manager
/// names one by (`arn:aws:ssm:<region>:<account>:patchbaseline/<id>`).
fn baseline_arn(region: &str, baseline_id: &str) -> String {
    format!("arn:aws:ssm:{region}:{ACCOUNT}:patchbaseline/{baseline_id}")
}

/// `CreatePatchBaseline` at `region`'s endpoint, asserting it succeeded and answering the
/// `BaselineId` it minted.
async fn create_ok(
    router: &MultiServiceRouter,
    case: &str,
    region: &str,
    body: &Value,
) -> String {
    let (status, response) = call_in_region(router, region, "CreatePatchBaseline", body).await;
    assert_eq!(
        status, 200,
        "case {case}: CreatePatchBaseline {body} must succeed, got {status} {response}"
    );
    response["BaselineId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case}: a create reports a BaselineId, got {response}"))
        .to_string()
}

/// A create body naming one approved patch, for a baseline of `operating_system`.
fn create_body(name: &str, operating_system: &str) -> Value {
    json!({
        "Name": name,
        "OperatingSystem": operating_system,
        "ApprovedPatches": [APPROVED_PATCH],
    })
}

/// `GetPatchBaseline` at [`REGION`]'s endpoint, asserting it succeeded.
async fn get_ok(router: &MultiServiceRouter, case: &str, baseline_id: &str) -> Value {
    let (status, response) = call_in_region(
        router,
        REGION,
        "GetPatchBaseline",
        &json!({ "BaselineId": baseline_id }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case}: GetPatchBaseline {baseline_id:?} must succeed, got {status} {response}"
    );
    response
}

/// The clause a refusal of `value` at the `baselineId` member states for the grammar.
fn grammar_clause(value: &str) -> String {
    format!(
        "Value '{value}' at 'baselineId' failed to satisfy constraint: Member must satisfy \
         regular expression pattern: {BASELINE_ID_EXPRESSION}"
    )
}

/// Every operation of this service whose input carries a `baselineId`
/// (`smithy_query(query="operation", operation="DeletePatchBaseline,GetPatchBaseline,
/// UpdatePatchBaseline,RegisterDefaultPatchBaseline,RegisterPatchBaselineForPatchGroup,
/// DeregisterPatchBaselineForPatchGroup,DescribeEffectivePatchesForPatchBaseline")`), each
/// with the OTHER members its input requires.
fn operations_carrying_a_baseline_id() -> Vec<(&'static str, Value)> {
    vec![
        ("DeletePatchBaseline", json!({})),
        ("GetPatchBaseline", json!({})),
        ("UpdatePatchBaseline", json!({ "Description": "a write" })),
        ("RegisterDefaultPatchBaseline", json!({})),
        (
            "RegisterPatchBaselineForPatchGroup",
            json!({ "PatchGroup": "grammar fleet" }),
        ),
        (
            "DeregisterPatchBaselineForPatchGroup",
            json!({ "PatchGroup": "grammar fleet" }),
        ),
        ("DescribeEffectivePatchesForPatchBaseline", json!({})),
    ]
}

/// RULE 1: a `baselineId` outside the grammar Patch Manager publishes for the member is
/// refused with that grammar quoted, at EVERY operation that carries one — whichever way the
/// value misses it, and whether or not the characters the model declares admit the value.
#[tokio::test]
async fn a_baseline_id_outside_the_published_grammar_is_refused_wherever_it_is_carried() {
    let router = router();

    // (case, the value the request carries). Every row is inside the character set and the
    // length band the MODEL declares for the member, so the grammar is the only requirement
    // it can break.
    let cases: Vec<(&str, String)> = vec![
        (
            "a well-formed id with one more character after it",
            "pb-0123456789abcdef0_x".to_string(),
        ),
        (
            "a well-formed id with a digit too many",
            "pb-0123456789abcdef01".to_string(),
        ),
        (
            "a well-formed id with a digit too few, padded to the length floor",
            "pb-0123456789abcdef::".to_string(),
        ),
        (
            "an id whose digits are not hexadecimal",
            "pb-0123456789abcdefg".to_string(),
        ),
        (
            "an id whose hexadecimal digits are upper case",
            "pb-0123456789ABCDEF0".to_string(),
        ),
        (
            "a baseline name rather than an id",
            "AWS-DefaultPatchBaselineXXX".to_string(),
        ),
        (
            "an ARN that does not open the value",
            format!("x{}", baseline_arn(REGION, "pb-0123456789abcdef0")),
        ),
    ];

    for (case, value) in &cases {
        for (operation, rest) in operations_carrying_a_baseline_id() {
            let mut body = rest;
            body["BaselineId"] = json!(value);
            let (status, response) = call_in_region(&router, REGION, operation, &body).await;
            assert_eq!(
                (status, error_code(&response).as_str()),
                (400, "ValidationException"),
                "case {case:?} at {operation}: expected 400 ValidationException for {value:?}, \
                 got {status} {response}"
            );
            let expected = format!("1 validation error detected: {}", grammar_clause(value));
            assert_eq!(
                error_message(&response),
                expected,
                "case {case:?} at {operation}: expected {expected:?}, got {response}"
            );
        }
    }
}

/// RULE 1, the other side: a value the grammar ADMITS reaches the lookup, so it is answered
/// by what the endpoint holds under it rather than refused for its form — and a value outside
/// BOTH the grammar and the published length band is refused for each of them.
#[tokio::test]
async fn a_value_the_grammar_admits_reaches_the_lookup() {
    let router = router();
    let held = create_ok(
        &router,
        "the held baseline",
        REGION,
        &create_body("Grammar.Held", "WINDOWS"),
    )
    .await;

    // (case, the value, the error code the read answers it with — `None` for one it serves).
    let admitted: Vec<(&str, String, Option<&str>)> = vec![
        ("the id of a baseline this endpoint holds", held.clone(), None),
        (
            "the ARN of that baseline",
            baseline_arn(REGION, &held),
            None,
        ),
        (
            "an id of the minted form nothing is held under",
            "pb-0123456789abcdef0".to_string(),
            Some("DoesNotExistException"),
        ),
        (
            "the ARN of an id nothing is held under",
            baseline_arn(REGION, "pb-0123456789abcdef0"),
            Some("DoesNotExistException"),
        ),
        (
            "the ARN of a baseline of another Region",
            baseline_arn(OTHER_REGION, &held),
            Some("InvalidResourceId"),
        ),
        (
            // Nothing of a value that merely OPENS with `arn` is held against the grammar:
            // the alternation's second branch is `arn` followed by anything.
            "an ARN of a resource that is no patch baseline",
            format!("arn:aws:ssm:{REGION}:{ACCOUNT}:document/AWS-RunPatchBaseline"),
            Some("InvalidResourceId"),
        ),
    ];
    for (case, value, expected) in &admitted {
        let (status, response) = call_in_region(
            &router,
            REGION,
            "GetPatchBaseline",
            &json!({ "BaselineId": value }),
        )
        .await;
        match expected {
            None => assert_eq!(
                status, 200,
                "case {case:?}: expected the read to be served, got {status} {response}"
            ),
            Some(code) => assert_eq!(
                (status, error_code(&response).as_str()),
                (400, *code),
                "case {case:?}: expected 400 {code}, got {status} {response}"
            ),
        }
    }

    // A value outside the grammar AND outside the length band the model declares is stated
    // against each of them, the grammar first.
    let short = "pb-0123456789abcde";
    let long = format!("pb-{}", "0".repeat(BASELINE_ID_MAX - 2));
    // (case, the value, the second clause the refusal states beside the grammar)
    let bounded: Vec<(&str, &str, String)> = vec![
        (
            "one character short of the published floor",
            short,
            format!(
                "Member must have length greater than or equal to {BASELINE_ID_MIN}"
            ),
        ),
        (
            "one character past the published ceiling",
            long.as_str(),
            format!("Member must have length less than or equal to {BASELINE_ID_MAX}"),
        ),
    ];
    for (case, value, bound) in &bounded {
        let (status, response) = call_in_region(
            &router,
            REGION,
            "GetPatchBaseline",
            &json!({ "BaselineId": value }),
        )
        .await;
        assert_eq!(
            (status, error_code(&response).as_str()),
            (400, "ValidationException"),
            "case {case:?}: expected 400 ValidationException, got {status} {response}"
        );
        let expected = format!(
            "2 validation errors detected: {}; Value '{value}' at 'baselineId' failed to \
             satisfy constraint: {bound}",
            grammar_clause(value)
        );
        assert_eq!(
            error_message(&response),
            expected,
            "case {case:?}: expected {expected:?}, got {response}"
        );
    }
}

/// RULE 2: a delete answers the `BaselineId` the request handed over, in the spelling it
/// handed it over in — whether the value named a baseline the account created, one Patch
/// Manager predefines, or no baseline at all.
#[tokio::test]
async fn a_delete_answers_the_identifier_the_request_named() {
    let router = router();

    // The baselines the rows below delete: one per row that names an account-created one, so
    // no row deletes a baseline another row named.
    let by_id = create_ok(
        &router,
        "the baseline named by its id",
        REGION,
        &create_body("Identity.ById", "WINDOWS"),
    )
    .await;
    let by_arn = create_ok(
        &router,
        "the baseline named by its ARN",
        REGION,
        &create_body("Identity.ByArn", "SUSE"),
    )
    .await;
    // The baseline Patch Manager predefines for an operating system is named by its full ARN
    // wherever a read reports it, and the bare id that ARN carries reaches the same baseline.
    let predefined = {
        let (status, response) = call_in_region(
            &router,
            REGION,
            "GetDefaultPatchBaseline",
            &json!({ "OperatingSystem": "MACOS" }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case the predefined baseline: GetDefaultPatchBaseline must succeed, got {status} \
             {response}"
        );
        response["BaselineId"]
            .as_str()
            .unwrap_or_else(|| {
                panic!("case the predefined baseline: a read reports a BaselineId, got {response}")
            })
            .to_string()
    };
    let predefined_id = predefined
        .rsplit_once('/')
        .map(|(_, id)| id.to_string())
        .unwrap_or_else(|| panic!("a baseline ARN names a resource, got {predefined:?}"));

    // (case, the value the delete names, the bare id the delete must leave absent — `None`
    // for a value no record of the account's is held under)
    let cases: Vec<(&str, String, Option<String>)> = vec![
        (
            "a baseline of the account, named by its id",
            by_id.clone(),
            Some(by_id),
        ),
        (
            "a baseline of the account, named by its ARN",
            baseline_arn(REGION, &by_arn),
            Some(by_arn),
        ),
        (
            "a baseline Patch Manager predefines, named by its ARN",
            predefined.clone(),
            None,
        ),
        (
            "the same predefined baseline, named by the bare id its ARN carries",
            predefined_id,
            None,
        ),
        (
            "an id of the minted form nothing is held under",
            "pb-0123456789abcdef0".to_string(),
            None,
        ),
        (
            "the ARN of a baseline of another account",
            format!("arn:aws:ssm:{REGION}:210987654321:patchbaseline/pb-0123456789abcdef0"),
            None,
        ),
    ];
    for (case, named, removed) in &cases {
        let (status, response) = call_in_region(
            &router,
            REGION,
            "DeletePatchBaseline",
            &json!({ "BaselineId": named }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the delete of {named:?} must be served, got {status} {response}"
        );
        assert_eq!(
            response["BaselineId"].as_str(),
            Some(named.as_str()),
            "case {case:?}: expected the delete to answer {named:?}, got {response}"
        );
        // The answer is no claim on its own: a baseline the account held is GONE from the
        // read that resolves its id, whichever spelling the delete named it by.
        if let Some(removed) = removed {
            let (status, read) = call_in_region(
                &router,
                REGION,
                "GetPatchBaseline",
                &json!({ "BaselineId": removed }),
            )
            .await;
            assert_eq!(
                (status, error_code(&read).as_str()),
                (400, "DoesNotExistException"),
                "case {case:?}: expected {removed:?} to be absent after the delete, got \
                 {status} {read}"
            );
        }
    }
}

/// RULE 3: a baseline carries the available-security-updates compliance status its own write
/// specified, and the one Patch Manager assigns of its own accord where the write specified
/// none and the baseline is one of the operating system the preference is supported for — so a
/// read reports the member for those baselines and reports it not at all for a baseline of
/// another operating system that no write specified it for.
#[tokio::test]
async fn a_baseline_carries_the_security_updates_compliance_status_its_write_specified() {
    let router = router();

    // (case, the create's own members, the status a read must then report, or `None` where
    // the read must report no such member at all)
    let cases: Vec<(&str, Value, Option<&str>)> = vec![
        (
            // The one operating system the preference is supported for: Patch Manager
            // assigns a status whether or not the create chose one.
            "a Windows create that named no status",
            create_body("Status.Defaulted", "WINDOWS"),
            Some(NON_COMPLIANT_SECURITY_UPDATES_STATUS),
        ),
        (
            "a Linux create that named no status",
            create_body("Status.Linux", "AMAZON_LINUX_2023"),
            None,
        ),
        (
            "a create for another operating system that named no status",
            create_body("Status.Ubuntu", "UBUNTU"),
            None,
        ),
        (
            "a create that named one of the two statuses",
            json!({
                "Name": "Status.Stated",
                "OperatingSystem": "WINDOWS",
                "ApprovedPatches": [APPROVED_PATCH],
                "AvailableSecurityUpdatesComplianceStatus": NON_COMPLIANT_SECURITY_UPDATES_STATUS,
            }),
            Some(NON_COMPLIANT_SECURITY_UPDATES_STATUS),
        ),
        (
            "a create that named the other status",
            json!({
                "Name": "Status.Chosen",
                "OperatingSystem": "WINDOWS",
                "ApprovedPatches": [APPROVED_PATCH],
                "AvailableSecurityUpdatesComplianceStatus": COMPLIANT_SECURITY_UPDATES_STATUS,
            }),
            Some(COMPLIANT_SECURITY_UPDATES_STATUS),
        ),
    ];
    for (case, body, expected) in &cases {
        let baseline_id = create_ok(&router, case, REGION, body).await;
        let reported = get_ok(&router, case, &baseline_id).await;
        assert_eq!(
            reported["AvailableSecurityUpdatesComplianceStatus"].as_str(),
            *expected,
            "case {case:?}: expected the status {expected:?}, got {reported}"
        );
    }

    // What an UPDATE leaves behind: the status it names, the one the baseline already carried
    // when it names none, and the nothing a replacing update leaves a member it left out —
    // the reading every member of an update of this service follows.
    // (case, the create's own members, the update's members, the status a read must then
    // report, or `None` where it must report no such member)
    let updates: Vec<(&str, Value, Value, Option<&str>)> = vec![
        (
            "an update that names a status where the create named none",
            create_body("Status.Updated.Set", "WINDOWS"),
            json!({ "AvailableSecurityUpdatesComplianceStatus": COMPLIANT_SECURITY_UPDATES_STATUS }),
            Some(COMPLIANT_SECURITY_UPDATES_STATUS),
        ),
        (
            "an update that names none where the create named one",
            json!({
                "Name": "Status.Updated.Kept",
                "OperatingSystem": "WINDOWS",
                "ApprovedPatches": [APPROVED_PATCH],
                "AvailableSecurityUpdatesComplianceStatus": NON_COMPLIANT_SECURITY_UPDATES_STATUS,
            }),
            json!({ "Description": "a write that names no status" }),
            Some(NON_COMPLIANT_SECURITY_UPDATES_STATUS),
        ),
        (
            "a replacing update of a Windows baseline that names none, which leaves the one \
             Patch Manager assigns",
            json!({
                "Name": "Status.Updated.Cleared",
                "OperatingSystem": "WINDOWS",
                "ApprovedPatches": [APPROVED_PATCH],
                "AvailableSecurityUpdatesComplianceStatus": COMPLIANT_SECURITY_UPDATES_STATUS,
            }),
            json!({ "Name": "Status.Replaced", "ApprovedPatches": [APPROVED_PATCH], "Replace": true }),
            Some(NON_COMPLIANT_SECURITY_UPDATES_STATUS),
        ),
        (
            "a replacing update of a Linux baseline that names none, which clears it",
            json!({
                "Name": "Status.Updated.Linux",
                "OperatingSystem": "AMAZON_LINUX_2023",
                "ApprovedPatches": [APPROVED_PATCH],
                "AvailableSecurityUpdatesComplianceStatus": COMPLIANT_SECURITY_UPDATES_STATUS,
            }),
            json!({ "Name": "Status.Replaced.Linux", "ApprovedPatches": [APPROVED_PATCH], "Replace": true }),
            None,
        ),
        (
            "an update of a Linux baseline that names none where the create named none either",
            create_body("Status.Updated.Never", "AMAZON_LINUX_2023"),
            json!({ "Description": "a write that names no status either" }),
            None,
        ),
    ];
    for (case, created, update, expected) in &updates {
        let baseline_id = create_ok(&router, case, REGION, created).await;
        let mut body = update.clone();
        body["BaselineId"] = json!(baseline_id);
        let (status, answered) =
            call_in_region(&router, REGION, "UpdatePatchBaseline", &body).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the update must be served, got {status} {answered}"
        );
        assert_eq!(
            answered["AvailableSecurityUpdatesComplianceStatus"].as_str(),
            *expected,
            "case {case:?}: expected the update to answer {expected:?}, got {answered}"
        );
        let reported = get_ok(&router, case, &baseline_id).await;
        assert_eq!(
            reported["AvailableSecurityUpdatesComplianceStatus"].as_str(),
            *expected,
            "case {case:?}: expected the read to report {expected:?}, got {reported}"
        );
    }
}

/// RULE 4: a patch-group listing's `NAME_PREFIX` names the patch GROUP, and
/// `OPERATING_SYSTEM` the baseline that group is registered with — so a prefix of the
/// baseline's name narrows nothing, and the prefix of a group's name reports its
/// registration.
#[tokio::test]
async fn a_patch_group_listing_filters_the_groups_own_name() {
    let router = router();

    // Two registrations whose group names share no prefix with their baselines' names, so a
    // prefix can only be of one or the other.
    let rows: &[(&str, &str, &str)] = &[
        // (the patch group, the baseline's name, the operating system it applies to)
        ("payments-fleet", "Prefix.Payments", "WINDOWS"),
        ("payments-staging", "Prefix.Staging", "SUSE"),
        ("reporting-fleet", "Prefix.Reporting", "WINDOWS"),
    ];
    for (group, name, operating_system) in rows {
        let baseline_id = create_ok(
            &router,
            group,
            REGION,
            &create_body(name, operating_system),
        )
        .await;
        let (status, response) = call_in_region(
            &router,
            REGION,
            "RegisterPatchBaselineForPatchGroup",
            &json!({ "BaselineId": baseline_id, "PatchGroup": group }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {group:?}: the register must be served, got {status} {response}"
        );
    }

    // (case, the filters, the groups the listing then reports, in ascending group order)
    let cases: Vec<(&str, Value, Vec<&str>)> = vec![
        (
            "no filter at all",
            json!([]),
            vec!["payments-fleet", "payments-staging", "reporting-fleet"],
        ),
        (
            "a prefix of two group names",
            json!([{ "Key": "NAME_PREFIX", "Values": ["payments-"] }]),
            vec!["payments-fleet", "payments-staging"],
        ),
        (
            "a whole group name",
            json!([{ "Key": "NAME_PREFIX", "Values": ["reporting-fleet"] }]),
            vec!["reporting-fleet"],
        ),
        (
            "a prefix carrying two values",
            json!([{ "Key": "NAME_PREFIX", "Values": ["payments-s", "reporting"] }]),
            vec!["payments-staging", "reporting-fleet"],
        ),
        (
            "a prefix of the BASELINES' names rather than of a group's",
            json!([{ "Key": "NAME_PREFIX", "Values": ["Prefix."] }]),
            vec![],
        ),
        (
            "a run inside a group's name rather than its start",
            json!([{ "Key": "NAME_PREFIX", "Values": ["fleet"] }]),
            vec![],
        ),
        (
            "the operating system of the baselines two groups resolve to",
            json!([{ "Key": "OPERATING_SYSTEM", "Values": ["WINDOWS"] }]),
            vec!["payments-fleet", "reporting-fleet"],
        ),
        (
            "both keys, met by one registration",
            json!([
                { "Key": "NAME_PREFIX", "Values": ["payments-"] },
                { "Key": "OPERATING_SYSTEM", "Values": ["SUSE"] },
            ]),
            vec!["payments-staging"],
        ),
    ];
    for (case, filters, expected) in &cases {
        let (status, response) = call_in_region(
            &router,
            REGION,
            "DescribePatchGroups",
            &json!({ "Filters": filters }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the listing must be served, got {status} {response}"
        );
        let listed: Vec<String> = response["Mappings"]
            .as_array()
            .unwrap_or_else(|| panic!("case {case:?}: a listing reports Mappings, got {response}"))
            .iter()
            .map(|mapping| {
                mapping["PatchGroup"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string()
            })
            .collect();
        assert_eq!(
            listed, *expected,
            "case {case:?}: expected the groups {expected:?}, got {listed:?}"
        );
        // Every reported mapping carries the basic information of the baseline its group
        // resolves to, which is what a client reads the mapping for.
        for mapping in response["Mappings"].as_array().unwrap_or(&Vec::new()) {
            assert!(
                mapping["BaselineIdentity"]["BaselineId"].as_str().is_some()
                    && mapping["BaselineIdentity"]["BaselineName"].as_str().is_some()
                    && mapping["BaselineIdentity"]["OperatingSystem"]
                        .as_str()
                        .is_some(),
                "case {case:?}: a mapping names the baseline its group resolves to, got \
                 {mapping}"
            );
        }
    }
}

/// Every patch-property filter key Patch Manager accepts on a catalogue read, in the order
/// its refusal lists them — the whole `PatchFilterKey` value set
/// (`smithy_query(query="shape", shape="PatchFilterKey")`: 19 values). Spelled out here
/// rather than read from the crate, so the vocabulary itself is what the assertions check.
const PATCH_FILTER_KEYS: &[&str] = &[
    "PATCH_SET",
    "PRODUCT",
    "PRODUCT_FAMILY",
    "CLASSIFICATION",
    "MSRC_SEVERITY",
    "PATCH_ID",
    "SECTION",
    "PRIORITY",
    "SEVERITY",
    "SECURITY",
    "NAME",
    "EPOCH",
    "VERSION",
    "RELEASE",
    "ARCH",
    "REPOSITORY",
    "ADVISORY_ID",
    "BUGZILLA_ID",
    "CVE_ID",
];

/// The published ceiling of a filter key's length (`smithy_query(query="shape",
/// shape="PatchOrchestratorFilter")`: `Key`, `length 1..128`) — a bound Patch Manager does
/// NOT hold a key to, which is what the long rows below are about.
const FILTER_KEY_MAX_LENGTH: usize = 128;

/// RULE 5: a catalogue read's filter key is held to the vocabulary Patch Manager searches on
/// and not to the length its member publishes, so a key outside the vocabulary is refused
/// with the sentence naming the whole vocabulary whatever the key's length.
#[tokio::test]
async fn an_unknown_catalogue_filter_key_names_the_whole_vocabulary() {
    let router = router();

    // (case, the key the request carries)
    let cases: Vec<(&str, String)> = vec![
        ("a key nothing declares", "NOT_A_KEY".to_string()),
        ("a key of the baseline listing", "OWNER".to_string()),
        (
            "a key of the patch-group listing",
            "OPERATING_SYSTEM".to_string(),
        ),
        ("a key in the wrong case", "product".to_string()),
        (
            "a key at the published ceiling of the member",
            "F".repeat(FILTER_KEY_MAX_LENGTH),
        ),
        (
            "a key one character past that ceiling",
            "F".repeat(FILTER_KEY_MAX_LENGTH + 1),
        ),
        (
            "a key far past that ceiling",
            "F".repeat(FILTER_KEY_MAX_LENGTH * 3),
        ),
    ];
    for (case, key) in &cases {
        let (status, response) = call_in_region(
            &router,
            REGION,
            "DescribeAvailablePatches",
            &json!({ "Filters": [{ "Key": key, "Values": ["anything"] }] }),
        )
        .await;
        assert_eq!(
            (status, error_code(&response).as_str()),
            (400, "ValidationException"),
            "case {case:?}: expected 400 ValidationException, got {status} {response}"
        );
        let expected = format!(
            "{key} is not a known filter key, allowed keys are {}",
            PATCH_FILTER_KEYS.join(",")
        );
        assert_eq!(
            error_message(&response),
            expected,
            "case {case:?}: expected {expected:?}, got {response}"
        );
        assert!(
            response["Patches"].is_null(),
            "case {case:?}: a refusal reports no patches, got {response}"
        );
    }

    // Every key of that vocabulary is one the read SEARCHES on rather than one it refuses:
    // beside a product, which is what a key only Linux packages carry needs, each is served.
    for key in PATCH_FILTER_KEYS {
        let (status, response) = call_in_region(
            &router,
            REGION,
            "DescribeAvailablePatches",
            &json!({
                "Filters": [
                    { "Key": "PRODUCT", "Values": ["AmazonLinux2"] },
                    { "Key": key, "Values": ["anything"] },
                ],
            }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case the accepted key {key}: expected the read to be served, got {status} \
             {response}"
        );
    }
}
