// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the condition clauses of an api's own RESOURCE POLICY written over the
//! CALLING PRINCIPAL: the account it belongs to, the identity whose policies are in force, the
//! class of credential it signed with and its unique id.
//!
//! THE RULE UNDER TEST:
//!
//! > For a method whose `authorizationType` is `AWS_IAM`, API Gateway authenticates the caller
//! > and decides the api's `policy` against it, so every global condition key naming that
//! > PRINCIPAL carries a value the clause is decided against: the ARN of the identity whose
//! > policies are in force (`aws:PrincipalArn`, the ROLE behind an assumed-role session), the
//! > account that identity belongs to (`aws:PrincipalAccount`), the class of credential
//! > presented (`aws:PrincipalType`) and the principal's unique id (`aws:userid`). The
//! > account-scoping document — a blanket `Allow` beside a `Deny` of `execute-api:Invoke` for
//! > `Principal: "*"` conditioned `StringNotEquals` on the caller's account — therefore SERVES
//! > a request signed by a principal of that account and refuses one of any other account
//! > `403`, with the sentence closed by the clause naming the api's own document. A key this
//! > plane holds no value for is left undecided, which never grants while it still refuses, and
//! > a method that authenticates NOBODY resolves no principal, so none of those keys is
//! > answered for it.
//!
//! The rows span what the rule generalises over: the KEY the clause is written over (each of
//! the four answered keys, and one global key naming the principal's organization that this
//! plane cannot answer), the OPERATOR it is written under (`StringEquals`, `StringNotEquals`,
//! `StringLike`, `ArnLike`, `Null`, and a set of values), whether the value it names is the
//! caller's, the EFFECT the conditioned statement states (a `Deny` that beats the caller's own
//! grant, and an `Allow` that rescues a caller whose own policies grant nothing), and the
//! method's own `authorizationType` (`AWS_IAM`, which authenticates a caller, and `NONE`, which
//! authenticates nobody).
//!
//! Every value a document names comes from the emulator's own records — the account contract,
//! the role the seeded session is of, the session the STS registry holds — so no account id,
//! role name or session name of one run is written into an expectation.
//!
//! Everything about the api is written through this service's control plane and every case
//! drives the real wire path — an HTTP request through the router to the api's own invoke host
//! — so what is asserted is what a client holding those credentials sees. The role, its
//! policies and the session the requests sign with are seeded by the sibling
//! `stage_invoke_identity_policy` suite's own helpers, so one session is recorded rather than a
//! second copy of it.
//!
//! The gates are `src/service/resource_policy.rs` (the document and the condition keys an
//! invoke publishes) and `src/service/invoke/execute_api_authorization.rs` (which resolves the
//! principal and answers those keys for it).

use serde_json::{json, Value};
use service_com_amazonaws_sts_awssecuritytokenservicev20110615::state as sts;

use crate::execute_api_data_plane::{
    deploy, integration_response, invoke, json_template, method_response, policy_document_of,
    put_integration, put_method, stored_policy_document, Invoked,
};
use crate::rest_api_lifecycle::{create_api, resource_under, string_member, Gateway};
use crate::stage_invoke_identity_policy::{
    allow, assert_refused, assert_served, credential, given_policy, given_session, role_arn,
    served_body, session_arn, Entity, Reason, SESSION_KEY_ID,
};

/// The Region the shared control-plane harness creates an api in, and so the Region of the
/// method ARN a refusal reports.
const REGION: &str = "us-east-1";

/// The stage the api is deployed to, the resource path of its `AWS_IAM` method, and the
/// resource path of the method that authenticates nobody.
const STAGE: &str = "prod";
const IAM_PATH: &str = "scoped";
const OPEN_PATH: &str = "open";

/// The IAM action an invoke of a deployed method asks for.
const INVOKE_ACTION: &str = "execute-api:Invoke";

/// The principal a refusal names for a request to a method that authenticates nobody: API
/// Gateway resolves no principal for such a request.
const ANONYMOUS: &str = "anonymous";

/// Two accounts this emulator does not serve, so no credential it holds belongs to either:
/// twelve digits, the width an AWS account id is written in.
const ANOTHER_ACCOUNT: &str = "111111111111";
const A_THIRD_ACCOUNT: &str = "999988887777";

/// The global condition keys naming the calling principal that this data plane answers, and
/// the one it does not.
///
/// Each is a key of the AWS General Reference's *Global condition context keys*:
/// `aws:PrincipalArn` ("the ARN of the principal that made the request"),
/// `aws:PrincipalAccount` ("the account the principal belongs to"), `aws:PrincipalType` (the
/// class of principal) and `aws:userid` ("the unique identifier of the principal"). The
/// organization key is published for a principal of an AWS Organizations account, which this
/// emulator holds no record of — so a clause over it is one the decision cannot answer.
const PRINCIPAL_ACCOUNT_KEY: &str = "aws:PrincipalAccount";
const PRINCIPAL_ARN_KEY: &str = "aws:PrincipalArn";
const PRINCIPAL_TYPE_KEY: &str = "aws:PrincipalType";
const USER_ID_KEY: &str = "aws:userid";
const UNANSWERED_KEY: &str = "aws:PrincipalOrgID";

/// What `aws:PrincipalType` answers for a credential vended as a session of a role, and what
/// it answers for an IAM user's own long-term key — the two classes a clause selects between.
const ASSUMED_ROLE_TYPE: &str = "AssumedRole";
const USER_TYPE: &str = "User";

/// The account this emulator serves, which every principal it holds belongs to.
fn own_account() -> String {
    ::engine::emulator_account_id().to_string()
}

/// The unique id `sts:GetCallerIdentity` reports for the seeded session, which is what
/// `aws:userid` answers: the role's own id and the session name, read from the STS registry's
/// own derivation rather than written out here.
fn session_user_id() -> String {
    let session_arn = session_arn();
    let session_name = session_arn
        .rsplit('/')
        .next()
        .expect("the session ARN names its session");
    format!("{}:{session_name}", sts::role_id(&role_arn()))
}

/// One api carrying a deployed `AWS_IAM` `GET` and a deployed `GET` that authenticates
/// nobody, each behind a `MOCK` integration.
struct Deployed {
    /// The api id.
    api: String,
}

impl Deployed {
    /// Stand the api up and deploy it, because what the data plane serves is read out of the
    /// DEPLOYMENT.
    async fn stand_up(gateway: &Gateway, name: &str) -> Self {
        let (api, root) = create_api(gateway, name).await;
        let deployed = Self { api };
        deployed.mock_method(gateway, &root, IAM_PATH, "AWS_IAM").await;
        deployed.mock_method(gateway, &root, OPEN_PATH, "NONE").await;
        deploy(gateway, &deployed.api, STAGE).await;
        deployed
    }

    /// One `GET` under the root on a `MOCK` integration answering the served body, whose
    /// method carries `authorization_type`.
    async fn mock_method(
        &self,
        gateway: &Gateway,
        root: &str,
        path_part: &str,
        authorization_type: &str,
    ) {
        let resource = resource_under(gateway, &self.api, root, path_part).await;
        put_method(
            gateway,
            &self.api,
            &resource,
            "GET",
            json!({ "authorizationType": authorization_type }),
        )
        .await;
        put_integration(gateway, &self.api, &resource, "GET", json!({ "type": "MOCK" })).await;
        method_response(gateway, &self.api, &resource, "GET", "200", json!({})).await;
        integration_response(
            gateway,
            &self.api,
            &resource,
            "GET",
            "200",
            json!({ "responseTemplates": json_template(&served_body()) }),
        )
        .await;
    }

    /// The ARN of the deployed `GET` on `path_part`: the resource a statement names it by, and
    /// the one a refusal reports — masked, when reported.
    fn method_arn(&self, path_part: &str) -> String {
        format!(
            "arn:aws:execute-api:{REGION}:{account}:{api}/{STAGE}/GET/{path_part}",
            account = own_account(),
            api = self.api,
        )
    }

    /// The ARN this api's own resources hang off, which is the prefix the `execute-api:/…`
    /// shorthand of a stored statement is expanded under.
    fn arn_prefix(&self) -> String {
        format!(
            "arn:aws:execute-api:{REGION}:{account}:{api}",
            account = own_account(),
            api = self.api,
        )
    }

    /// `UpdateRestApi` replacing `/policy` with `document`, then `CreateDeployment` so the
    /// stage serves the api as it now stands. The document is read back through `GetRestApi`,
    /// so each case proves the round trip it then invokes against.
    async fn set_policy(&self, gateway: &Gateway, case: &str, document: &Value) {
        let patch = json!({
            "patchOperations": [
                { "op": "replace", "path": "/policy", "value": document.to_string() }
            ]
        });
        let patched = gateway
            .call("PATCH", &format!("/restapis/{}", self.api), Some(patch))
            .await;
        assert_eq!(
            patched.status, 200,
            "case {case}: expected UpdateRestApi to answer 200, got {} with {:?}",
            patched.status, patched.body
        );
        let read = gateway
            .call("GET", &format!("/restapis/{}", self.api), None)
            .await;
        assert_eq!(
            read.status, 200,
            "case {case}: expected GetRestApi to answer 200, got {} with {:?}",
            read.status, read.body
        );
        assert_eq!(
            policy_document_of(&string_member(&read.body, "policy", case), case),
            stored_policy_document(document, &self.arn_prefix()),
            "case {case}: expected GetRestApi to report the policy that was set"
        );
        deploy(gateway, &self.api, STAGE).await;
    }

    /// One answered invoke of the `AWS_IAM` method, signed with the seeded session's
    /// credential.
    async fn invoke_signed(&self, gateway: &Gateway) -> Invoked {
        let scope = credential(SESSION_KEY_ID);
        invoke(
            gateway,
            &self.api,
            "GET",
            &format!("/{STAGE}/{IAM_PATH}"),
            &[("authorization", scope.as_str())],
        )
        .await
    }

    /// One answered invoke of the method that authenticates nobody, carrying no credential at
    /// all.
    async fn invoke_anonymous(&self, gateway: &Gateway) -> Invoked {
        invoke(
            gateway,
            &self.api,
            "GET",
            &format!("/{STAGE}/{OPEN_PATH}"),
            &[],
        )
        .await
    }
}

/// The ACCOUNT-SCOPING document, as AWS's own resource-policy examples write one: a `Deny` of
/// the invoke for every principal whose account is not `account`, beside a blanket `Allow`.
fn account_scoped(account: &str) -> Value {
    json!({
        "Version": "2012-10-17",
        "Statement": [
            {
                "Effect": "Deny",
                "Principal": "*",
                "Action": INVOKE_ACTION,
                "Resource": "execute-api:/*",
                "Condition": { "StringNotEquals": { PRINCIPAL_ACCOUNT_KEY: account } },
            },
            {
                "Effect": "Allow",
                "Principal": "*",
                "Action": INVOKE_ACTION,
                "Resource": "execute-api:/*",
            },
        ]
    })
}

/// A document whose one statement states `effect` for every principal over every path of the
/// api, under the condition `condition`.
fn conditioned(effect: &str, condition: Value) -> Value {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": effect,
            "Principal": "*",
            "Action": INVOKE_ACTION,
            "Resource": "execute-api:/*",
            "Condition": condition,
        }]
    })
}

/// THE RULE: the account-scoping document admits a caller of the account it names and refuses
/// one of any other account — so the two cases are distinguishable, which is the whole point
/// of writing one.
#[tokio::test]
async fn an_account_scoped_document_admits_its_own_account_and_refuses_another() {
    let gateway = Gateway::new();
    let deployed = Deployed::stand_up(&gateway, "account-scoped").await;
    given_session(&gateway);
    // The caller's own policies allow nothing at all, so the document's blanket `Allow` is the
    // only grant there is and each row is decided by its condition alone.
    given_policy(&gateway, Entity::Role, None);
    let method = deployed.method_arn(IAM_PATH);

    // Rows differ along the account the deny is scoped to: the caller's own, two accounts no
    // credential of this emulator belongs to, and a set of values holding the caller's own
    // beside one that is not.
    let rows: Vec<(&str, Value, bool)> = vec![
        ("the caller's own account", account_scoped(&own_account()), true),
        ("another account entirely", account_scoped(ANOTHER_ACCOUNT), false),
        ("a third account", account_scoped(A_THIRD_ACCOUNT), false),
        (
            "a set holding the caller's own account",
            account_scoped_set(&[ANOTHER_ACCOUNT, &own_account()]),
            true,
        ),
        (
            "a set holding neither the caller's account",
            account_scoped_set(&[ANOTHER_ACCOUNT, A_THIRD_ACCOUNT]),
            false,
        ),
    ];
    for (case, document, served) in &rows {
        deployed.set_policy(&gateway, case, document).await;
        let answered = deployed.invoke_signed(&gateway).await;
        if *served {
            assert_served(case, &answered);
        } else {
            // The document's own deny refused it, which no grant lifts — the clause that
            // names the resource-based class.
            assert_refused(
                case,
                &answered,
                &session_arn(),
                &method,
                Reason::ResourceDeny,
            );
        }
    }

    // A method that authenticates NOBODY resolves no principal, so the account clause carries
    // no value to be decided against: the deny still refuses, and the refusal names the
    // anonymous principal rather than a session.
    let case = "the caller's own account, on a method authenticating nobody";
    deployed
        .set_policy(&gateway, case, &account_scoped(&own_account()))
        .await;
    let answered = deployed.invoke_anonymous(&gateway).await;
    assert_refused(
        case,
        &answered,
        ANONYMOUS,
        &deployed.method_arn(OPEN_PATH),
        Reason::ResourceDeny,
    );
}

/// The account-scoping document whose clause names a SET of accounts rather than one.
fn account_scoped_set(accounts: &[&str]) -> Value {
    let mut document = account_scoped(accounts[0]);
    document["Statement"][0]["Condition"]["StringNotEquals"][PRINCIPAL_ACCOUNT_KEY] =
        json!(accounts);
    document
}

/// THE RULE: every global condition key naming the calling principal is DECIDED against the
/// principal the method authenticated — in both directions, since a `Deny` beats the caller's
/// own grant and an `Allow` rescues a caller whose own policies grant nothing — while a key
/// this plane holds no value for stays undecided, granting nothing and refusing still.
#[tokio::test]
async fn every_principal_key_the_invoke_answers_decides_its_clause() {
    let gateway = Gateway::new();
    let deployed = Deployed::stand_up(&gateway, "principal-keys").await;
    given_session(&gateway);
    let method = deployed.method_arn(IAM_PATH);
    let another_role = format!("arn:aws:iam::{}:role/someone-else", own_account());

    // Rows differ along the KEY the clause is written over, the OPERATOR it is written under,
    // and whether the value it names is this caller's — including one key this plane cannot
    // answer at all, whose clause is decided by neither reading.
    type Row = (&'static str, Value, Answered);
    let rows: Vec<Row> = vec![
        (
            "the account the principal belongs to",
            json!({ "StringEquals": { PRINCIPAL_ACCOUNT_KEY: own_account() } }),
            Answered::Matches,
        ),
        (
            "another account",
            json!({ "StringEquals": { PRINCIPAL_ACCOUNT_KEY: ANOTHER_ACCOUNT } }),
            Answered::DoesNot,
        ),
        (
            "every account but another one",
            json!({ "StringNotEquals": { PRINCIPAL_ACCOUNT_KEY: ANOTHER_ACCOUNT } }),
            Answered::Matches,
        ),
        (
            // "For IAM roles, the request context returns the ARN of the role, not the ARN of
            // the user that assumed the role" (`aws:PrincipalArn`), so the identity whose
            // policies are in force is what the key answers with.
            "the role behind the session",
            json!({ "StringEquals": { PRINCIPAL_ARN_KEY: role_arn() } }),
            Answered::Matches,
        ),
        (
            "every role of the account, by ARN pattern",
            json!({ "ArnLike": { PRINCIPAL_ARN_KEY: format!("arn:aws:iam::{}:role/*", own_account()) } }),
            Answered::Matches,
        ),
        (
            "another role of the account",
            json!({ "StringEquals": { PRINCIPAL_ARN_KEY: another_role } }),
            Answered::DoesNot,
        ),
        (
            "any principal ARN at all",
            json!({ "StringLike": { PRINCIPAL_ARN_KEY: "*" } }),
            Answered::Matches,
        ),
        (
            "a principal ARN being carried at all",
            json!({ "Null": { PRINCIPAL_ARN_KEY: "false" } }),
            Answered::Matches,
        ),
        (
            "the class of credential a role session presents",
            json!({ "StringEquals": { PRINCIPAL_TYPE_KEY: ASSUMED_ROLE_TYPE } }),
            Answered::Matches,
        ),
        (
            "the class of credential an IAM user presents",
            json!({ "StringEquals": { PRINCIPAL_TYPE_KEY: USER_TYPE } }),
            Answered::DoesNot,
        ),
        (
            "the unique id of the session",
            json!({ "StringEquals": { USER_ID_KEY: session_user_id() } }),
            Answered::Matches,
        ),
        (
            "the unique id of another session of the role",
            json!({ "StringEquals": { USER_ID_KEY: format!("{}:other", sts::role_id(&role_arn())) } }),
            Answered::DoesNot,
        ),
        (
            "a key this plane holds no value for",
            json!({ "StringEquals": { UNANSWERED_KEY: "o-abc123" } }),
            Answered::Undecided,
        ),
    ];
    for (case, condition, answered) in &rows {
        // An ALLOW conditioned on the key rescues a caller whose own policies allow nothing:
        // either grant suffices, so the row is served exactly where the clause holds.
        given_policy(&gateway, Entity::Role, None);
        let rescue = format!("{case}, allowing");
        deployed
            .set_policy(&gateway, &rescue, &conditioned("Allow", condition.clone()))
            .await;
        let served = deployed.invoke_signed(&gateway).await;
        if *answered == Answered::Matches {
            assert_served(&rescue, &served);
        } else {
            assert_refused(
                &rescue,
                &served,
                &session_arn(),
                &method,
                Reason::NoIdentityGrant,
            );
        }

        // A DENY conditioned on the same key beats the grant the caller's own policies DO
        // give — except where the clause does not hold, which a decided key reports and an
        // undecided one cannot.
        given_policy(&gateway, Entity::Role, Some(&allow(INVOKE_ACTION, &method)));
        let refusal = format!("{case}, denying");
        deployed
            .set_policy(&gateway, &refusal, &conditioned("Deny", condition.clone()))
            .await;
        let denied = deployed.invoke_signed(&gateway).await;
        if *answered == Answered::DoesNot {
            assert_served(&refusal, &denied);
        } else {
            assert_refused(
                &refusal,
                &denied,
                &session_arn(),
                &method,
                Reason::ResourceDeny,
            );
        }
    }
}

/// What one condition clause is for this caller.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Answered {
    /// The key carries a value and the clause holds for it: an `Allow` grants and a `Deny`
    /// refuses.
    Matches,
    /// The key carries a value and the clause does NOT hold for it: an `Allow` grants nothing
    /// and a `Deny` refuses nothing.
    DoesNot,
    /// This plane holds no value for the key, so the clause cannot be decided: it never
    /// grants, and it still refuses.
    Undecided,
}
