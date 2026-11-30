// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for what a share of a Resolver rule RECORDS, across
//! `PutResolverRulePolicy` and `GetResolverRulePolicy`.
//!
//! The rule under test: a rule's resource policy is the share of that rule, and
//! a share reaches the accounts OTHER than the one that owns the rule — the
//! owning account already reaches its own rule — so a principal naming that
//! account itself grants nothing and is not recorded. Such a principal is
//! dropped from the document the rule holds, a statement left granting to
//! nobody is dropped with it, and a document left with no statement leaves the
//! rule holding no policy at all, so a read answers the document that grants
//! nothing. The write itself is unaffected: it answers HTTP 200 with
//! `ReturnValue` true for a document that records nothing, exactly as it does
//! for one that shares the rule with somebody.
//!
//! An account is named either by its bare id or by its root ARN, in any
//! partition — two spellings of the one whole account — so each suite spans
//! both, while a principal that names something else (an identity INSIDE the
//! owning account, a service, the wildcard that names every principal) is kept.
//! No row is tied to one document: each table varies the form the principal is
//! written in, how many accounts and statements the document names, and which
//! grants survive beside the dropped one.
//!
//! Every case goes over the wire the service actually speaks (awsJson1_1,
//! `POST /` with `X-Amz-Target: Route53Resolver.<OperationName>`), through the
//! same router the emulator mounts, so what is asserted is the HTTP behaviour
//! and not a handler called directly. The transport helpers are the shared ones
//! in [`super::harness`].

use serde_json::{json, Value};
use service_com_amazonaws_route53resolver_route53resolver::state::EMPTY_POLICY_DOCUMENT;
use smithy_server_runtime::MultiServiceRouter;

use super::harness::{emulator, ok, string_member, ACCOUNT};

/// An account that is not the one this emulator's resources belong to, so a
/// statement naming it really shares the rule with somebody else.
const OTHER_ACCOUNT: &str = "123456789012";

/// A second such account, for the documents that share one rule with more than
/// one account.
const THIRD_ACCOUNT: &str = "210987654321";

/// Create a SYSTEM Resolver rule and answer its `Arn`. A SYSTEM rule needs no
/// Resolver endpoint and no target addresses, so a policy case needs nothing
/// else stored.
async fn system_rule(router: &MultiServiceRouter, creator: &str) -> String {
    let created = ok(
        router,
        "CreateResolverRule",
        json!({
            "CreatorRequestId": creator,
            "Name": creator,
            "RuleType": "SYSTEM",
            "DomainName": format!("{creator}.example.internal."),
        }),
    )
    .await;
    let rule = created
        .get("ResolverRule")
        .expect("the create answers a ResolverRule");
    string_member(rule, "Arn")
}

/// The `ResolverRulePolicy` a read of `arn` reports.
async fn stored_policy(router: &MultiServiceRouter, arn: &str) -> String {
    let read = ok(router, "GetResolverRulePolicy", json!({ "Arn": arn })).await;
    string_member(&read, "ResolverRulePolicy")
}

/// Write `policy` for `arn` and assert the write reported success: a document
/// that records no share is accepted like any other.
async fn put_policy(router: &MultiServiceRouter, case: &str, arn: &str, policy: &str) {
    let written = ok(
        router,
        "PutResolverRulePolicy",
        json!({ "Arn": arn, "ResolverRulePolicy": policy }),
    )
    .await;
    assert_eq!(
        written.get("ReturnValue"),
        Some(&Value::Bool(true)),
        "case {case:?}: PutResolverRulePolicy must report ReturnValue true, got {written}"
    );
}

/// The ARN of the root user of `account` in `partition` — one of the two
/// spellings of a whole account named as a principal, and the one a policy store
/// reports an account in.
fn account_root_in(partition: &str, account: &str) -> String {
    format!("arn:{partition}:iam::{account}:root")
}

/// The same ARN in the partition this emulator's own ARNs carry.
fn account_root(account: &str) -> String {
    account_root_in("aws", account)
}

/// The `Action` section of a rule-sharing statement: the operations a share of a
/// Resolver rule delegates, which a document the write attaches has to name.
///
/// Source: the model's documentation of the member that carries the document,
/// `smithy_query(query="doc",shape="PutResolverRulePolicyRequest",member="ResolverRulePolicy")`,
/// which lists the operations "you can specify ... in the `Action` section of
/// the statement".
fn shared_actions() -> Value {
    json!([
        "route53resolver:GetResolverRule",
        "route53resolver:AssociateResolverRule",
        "route53resolver:DisassociateResolverRule",
        "route53resolver:ListResolverRules",
        "route53resolver:ListResolverRuleAssociations",
    ])
}

/// One statement sharing `arn` with `principal`.
fn share_statement(principal: Value, arn: &str) -> Value {
    json!({
        "Effect": "Allow",
        "Principal": principal,
        "Action": shared_actions(),
        "Resource": arn,
    })
}

/// A whole document carrying `statements`.
fn policy_document(statements: Value) -> String {
    json!({ "Version": "2012-10-17", "Statement": statements }).to_string()
}

/// A document whose only statement shares `arn` with `principal`.
fn shared_with(principal: Value, arn: &str) -> String {
    policy_document(json!([share_statement(principal, arn)]))
}

/// A document that names nobody but the rule's own owner account records no
/// share, so the rule is left with no policy and the read answers the document
/// that grants nothing — whichever form the owner is named in, and however many
/// statements name it.
#[tokio::test]
async fn a_share_with_the_rules_own_owner_records_nothing() {
    let router = emulator();
    let arn = system_rule(&router, "self-share-nothing").await;

    // The share every row starts from, so a row that answers the empty
    // document has really cleared a policy the rule was holding rather than
    // reporting one that was never written.
    let real_share = shared_with(json!({ "AWS": OTHER_ACCOUNT }), &arn);
    let real_share_stored = shared_with(json!({ "AWS": account_root(OTHER_ACCOUNT) }), &arn);

    // Rows differ in how the owner account is named, how many values and
    // statements name it, and which optional elements the statement states.
    let cases: Vec<(&str, String)> = vec![
        (
            "the owner by its bare account id",
            shared_with(json!({ "AWS": ACCOUNT }), &arn),
        ),
        (
            "the owner by its root ARN",
            shared_with(json!({ "AWS": account_root(ACCOUNT) }), &arn),
        ),
        (
            "the owner by its root ARN in the China partition",
            shared_with(json!({ "AWS": account_root_in("aws-cn", ACCOUNT) }), &arn),
        ),
        (
            "the owner by its root ARN in the GovCloud partition",
            shared_with(
                json!({ "AWS": account_root_in("aws-us-gov", ACCOUNT) }),
                &arn,
            ),
        ),
        (
            "the owner as a one-element principal list",
            shared_with(json!({ "AWS": [ACCOUNT] }), &arn),
        ),
        (
            "the owner twice, once in each of its spellings",
            shared_with(json!({ "AWS": [ACCOUNT, account_root(ACCOUNT)] }), &arn),
        ),
        (
            "the owner, in the statement written as the object itself",
            policy_document(share_statement(json!({ "AWS": ACCOUNT }), &arn)),
        ),
        (
            "two statements, each naming the owner",
            policy_document(json!([
                share_statement(json!({ "AWS": ACCOUNT }), &arn),
                share_statement(json!({ "AWS": account_root(ACCOUNT) }), &arn),
            ])),
        ),
        (
            "the owner, in a statement with a Sid and a Condition",
            json!({
                "Version": "2012-10-17",
                "Statement": [{
                    "Sid": "ShareWithMyself",
                    "Effect": "Allow",
                    "Principal": { "AWS": ACCOUNT },
                    "Action": shared_actions(),
                    "Resource": arn,
                    "Condition": { "StringEquals": { "aws:PrincipalOrgID": "o-example" } },
                }],
            })
            .to_string(),
        ),
        (
            "the owner, with no Version element",
            json!({ "Statement": [share_statement(json!({ "AWS": ACCOUNT }), &arn)] })
                .to_string(),
        ),
    ];

    for (case, self_share) in cases {
        put_policy(&router, case, &arn, &real_share).await;
        let before = stored_policy(&router, &arn).await;
        assert_eq!(
            before, real_share_stored,
            "case {case:?}: the share to set up must be stored first, got {before:?}"
        );

        put_policy(&router, case, &arn, &self_share).await;
        let read = stored_policy(&router, &arn).await;
        assert_eq!(
            read, EMPTY_POLICY_DOCUMENT,
            "case {case:?}: a share naming nobody but the owner must store nothing, \
             so the read must report {EMPTY_POLICY_DOCUMENT}, got {read:?}"
        );
        // The read changed nothing: a second one answers the same document.
        let reread = stored_policy(&router, &arn).await;
        assert_eq!(
            reread, EMPTY_POLICY_DOCUMENT,
            "case {case:?}: a second read must report {EMPTY_POLICY_DOCUMENT}, got {reread:?}"
        );
    }
}

/// A document that names the owner account BESIDE somebody else records the
/// grants to that somebody else: the owner's own grant is dropped, every other
/// grant stays, and a statement that named the owner alone is dropped from the
/// document.
#[tokio::test]
async fn a_share_naming_the_owner_beside_others_records_the_other_grants() {
    let router = emulator();
    let arn = system_rule(&router, "self-share-beside").await;

    let owner_role = format!("arn:aws:iam::{ACCOUNT}:role/auditor");

    // Rows differ in WHO is named beside the owner and how: another account,
    // two of them, an account in the other spelling, an identity inside the
    // owning account, a principal of another type, the wildcard — and in
    // whether the owner is named in its own statement or beside the others.
    let cases: Vec<(&str, String, String)> = vec![
        (
            "the owner and another account in one statement",
            shared_with(json!({ "AWS": [ACCOUNT, OTHER_ACCOUNT] }), &arn),
            shared_with(json!({ "AWS": account_root(OTHER_ACCOUNT) }), &arn),
        ),
        (
            "another account and the owner, in that order",
            shared_with(json!({ "AWS": [OTHER_ACCOUNT, ACCOUNT] }), &arn),
            shared_with(json!({ "AWS": account_root(OTHER_ACCOUNT) }), &arn),
        ),
        (
            "the owner by its root ARN beside another account",
            shared_with(
                json!({ "AWS": [account_root(ACCOUNT), OTHER_ACCOUNT] }),
                &arn,
            ),
            shared_with(json!({ "AWS": account_root(OTHER_ACCOUNT) }), &arn),
        ),
        (
            "the owner and two other accounts",
            shared_with(
                json!({ "AWS": [ACCOUNT, OTHER_ACCOUNT, THIRD_ACCOUNT] }),
                &arn,
            ),
            shared_with(
                json!({ "AWS": [account_root(OTHER_ACCOUNT), account_root(THIRD_ACCOUNT)] }),
                &arn,
            ),
        ),
        (
            "the owner beside a role inside the owner's own account",
            shared_with(json!({ "AWS": [ACCOUNT, owner_role.clone()] }), &arn),
            shared_with(json!({ "AWS": owner_role.clone() }), &arn),
        ),
        (
            "the owner beside a service principal",
            shared_with(
                json!({ "AWS": ACCOUNT, "Service": "ram.amazonaws.com" }),
                &arn,
            ),
            shared_with(json!({ "Service": "ram.amazonaws.com" }), &arn),
        ),
        (
            "one statement naming the owner, one naming another account",
            policy_document(json!([
                share_statement(json!({ "AWS": ACCOUNT }), &arn),
                share_statement(json!({ "AWS": OTHER_ACCOUNT }), &arn),
            ])),
            policy_document(json!([share_statement(
                json!({ "AWS": account_root(OTHER_ACCOUNT) }),
                &arn,
            )])),
        ),
        (
            "two statements naming another account, one of them the owner too",
            policy_document(json!([
                share_statement(json!({ "AWS": [ACCOUNT, OTHER_ACCOUNT] }), &arn),
                share_statement(json!({ "AWS": THIRD_ACCOUNT }), &arn),
            ])),
            policy_document(json!([
                share_statement(json!({ "AWS": account_root(OTHER_ACCOUNT) }), &arn),
                share_statement(json!({ "AWS": account_root(THIRD_ACCOUNT) }), &arn),
            ])),
        ),
        // The wildcard names EVERY principal, not the owner alone, so it is a
        // share like any other and nothing about it is dropped.
        (
            "the wildcard principal",
            shared_with(json!("*"), &arn),
            shared_with(json!("*"), &arn),
        ),
        (
            "the wildcard under the account principal type",
            shared_with(json!({ "AWS": "*" }), &arn),
            shared_with(json!({ "AWS": "*" }), &arn),
        ),
    ];

    for (case, submitted, recorded) in cases {
        put_policy(&router, case, &arn, &submitted).await;
        let read = stored_policy(&router, &arn).await;
        assert_eq!(
            read, recorded,
            "case {case:?}: the read must report the grants the share records, got {read:?}"
        );
        // What a read reports is itself a document the write records unchanged:
        // putting it back stores the same bytes again, so a client that reads
        // its share and writes it back changes nothing.
        put_policy(&router, case, &arn, &read).await;
        let reread = stored_policy(&router, &arn).await;
        assert_eq!(
            reread, recorded,
            "case {case:?}: re-writing the reported document must record the same \
             document, got {reread:?}"
        );
    }
}

/// The write replaces what the rule holds, so a self-share clears the share the
/// rule carried and a later document records a share again.
#[tokio::test]
async fn a_self_share_clears_the_share_the_rule_carried() {
    let router = emulator();
    let arn = system_rule(&router, "self-share-replaces").await;

    // The sequence is walked in order, each write replacing what the one before
    // it recorded: a share, the self-share that clears it, another share, and a
    // self-share naming the owner in its other spelling.
    let sequence: Vec<(&str, String, String)> = vec![
        (
            "a share with another account",
            shared_with(json!({ "AWS": OTHER_ACCOUNT }), &arn),
            shared_with(json!({ "AWS": account_root(OTHER_ACCOUNT) }), &arn),
        ),
        (
            "a share with the owner alone, which clears it",
            shared_with(json!({ "AWS": ACCOUNT }), &arn),
            EMPTY_POLICY_DOCUMENT.to_string(),
        ),
        (
            "a share with a second account, after the clearing",
            shared_with(json!({ "AWS": THIRD_ACCOUNT }), &arn),
            shared_with(json!({ "AWS": account_root(THIRD_ACCOUNT) }), &arn),
        ),
        (
            "a share with the owner by its root ARN, which clears it again",
            shared_with(json!({ "AWS": account_root(ACCOUNT) }), &arn),
            EMPTY_POLICY_DOCUMENT.to_string(),
        ),
    ];

    for (case, submitted, recorded) in sequence {
        put_policy(&router, case, &arn, &submitted).await;
        let read = stored_policy(&router, &arn).await;
        assert_eq!(
            read, recorded,
            "case {case:?}: the read must report what the last write recorded, got {read:?}"
        );
    }
}
