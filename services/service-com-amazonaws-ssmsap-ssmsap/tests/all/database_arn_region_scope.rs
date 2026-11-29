// SPDX-License-Identifier: CC0-1.0

//! The Region a `DatabaseArn` names its database in, driven over the wire.
//!
//! RULE: a resource ARN embeds the Region of the resource it names, and this service is
//! regional, so the ARN a registration supplies for its SAP HANA database names a
//! database of the Region the registration was made in only when it embeds that Region
//! (or embeds no Region at all, the form AWS writes a resource no Region scopes with).
//! An ARN spelling another Region names a resource of that Region's partition, so it is
//! no database of this one: no listing of this Region reports it, the database-scoped
//! resource-permission calls refuse it as the modelled `ValidationException`, and the
//! ARN-keyed tagging calls answer it as a resource that is not here. The ARN a
//! registration supplies is the only ARN this store does not mint itself, so it is the
//! one place a Region other than the partition's could enter it — `UpdateApplicationSettings`
//! replaces that ARN and is read by the same rule.
//!
//! Every case goes through the real router (the harness
//! `tests/all/application_lifecycle.rs` owns), so the restJson1 routing, the boundary
//! constraint walk, the handler and the response serialization all run exactly as they do
//! in the emulator binary. Nothing reaches into `crate::state`: a database is only
//! believed held when `ListDatabases` reports its ARN and the calls that take one resolve
//! it.
//!
//! The table spans what the rule generalises over: the Region the ARN embeds (the
//! registering one, a neighbouring one differing in a single character, two far ones, none
//! at all), the service that minted it (this one and two others, since the Region scope is
//! not this service's alone), the form of its resource field (`/`- and `:`-separated), and
//! whether the registration also named databases by credential, which the rule leaves
//! alone. The issue's `eu-west-1` registration made at the `us-east-1` endpoint is ONE row.

use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

use serde_json::{json, Map, Value};
use service_com_amazonaws_ssmsap_ssmsap::ops::types::PERMISSION_ACTION_TYPE_VALUES;

use crate::application_lifecycle::{tag_pairs, valid_registration, Emulator, Reply, REGION};
use crate::list_databases::{credentials, listed};
use crate::resource_permissions::{
    assert_invalid_database_arn, assert_not_found, assert_policy_grants, get_in_region, policy,
    put_in_region, RESOURCE_ARN_MEMBER,
};
use crate::resource_tags::list_tags_in_region;
use crate::tag_resource::tag_in_region;
use crate::untag_resource::untag_in_region;

/// The account every emulated ARN carries, from the core's single source of truth.
const ACCOUNT: &str = engine::EMULATOR_ACCOUNT_ID;

/// A second regional endpoint, so the SAME ARN can be presented at the Region it embeds
/// and at the Region the registration naming it was made in.
const FAR_REGION: &str = "eu-west-1";

/// How long a poll for a change the clock owes an application may go on before the case
/// fails. Generous on purpose: nothing in the emulator sleeps, so every wait below looks
/// again for the CONDITION and this only stops a broken build polling forever. It pins
/// nothing about how fast the host runs.
const SETTLE_DEADLINE: Duration = Duration::from_secs(60);

/// How long a poll loop waits before looking again.
const POLL_PAUSE: Duration = Duration::from_millis(50);

/// The `ApplicationStatus` a registration whose discovery succeeded settles in.
const ACTIVATED: &str = "ACTIVATED";

/// An `ssm-sap` database ARN of `region` — the spelling this service mints for the
/// database `database_id` of `application_id`. An EMPTY `region` spells an ARN that embeds
/// no Region, which is a well-formed ARN (`arn:aws:s3:::bucket` is AWS's own example of
/// the form).
fn ssm_sap_database_arn(region: &str, application_id: &str, database_id: &str) -> String {
    format!("arn:aws:ssm-sap:{region}:{ACCOUNT}:database/{application_id}/{database_id}")
}

/// One registration naming a database by ARN, and whether the Region it is made in holds
/// the database that ARN names.
struct Case {
    /// How an assertion names the row.
    name: &'static str,
    application_id: &'static str,
    /// An `ApplicationType` value the registration carries. A HANA registration must name
    /// credentials and an ABAP one must name none
    /// (`service_com_amazonaws_ssmsap_ssmsap::state::CONDITIONALLY_REQUIRED_MEMBERS`).
    application_type: &'static str,
    /// The `DatabaseName` of each `ApplicationCredential` the registration carries, whose
    /// databases are this application's own sub-resources whatever the ARN names.
    credential_databases: &'static [&'static str],
    /// The `DatabaseArn` the registration carries.
    database_arn: String,
    /// Whether the Region the registration is made in holds the database that ARN names.
    held: bool,
}

impl Case {
    /// The ARNs `ListDatabases` must report for this registration, in no particular order:
    /// the sub-resource ARN of every database a credential named, plus the supplied ARN
    /// when this Region holds the database it names.
    fn expected_arns(&self) -> BTreeSet<String> {
        let mut arns: BTreeSet<String> = self
            .credential_databases
            .iter()
            .map(|database_id| ssm_sap_database_arn(REGION, self.application_id, database_id))
            .collect();
        if self.held {
            arns.insert(self.database_arn.clone());
        }
        arns
    }
}

/// The rows. Every registration is made at [`REGION`]'s endpoint.
fn cases() -> Vec<Case> {
    vec![
        // This service's own database ARN, of the Region the registration is made in: the
        // database of another application of this Region, which this one connects to.
        Case {
            name: "an ssm-sap database ARN of the registering Region",
            application_id: "scope-home",
            application_type: "SAP_ABAP",
            credential_databases: &[],
            database_arn: ssm_sap_database_arn(REGION, "scope-home-source", "TNT1"),
            held: true,
        },
        // The registration the issue records: an ABAP application registered at one
        // endpoint naming a database ARN that spells a far Region.
        Case {
            name: "an ssm-sap database ARN of another Region",
            application_id: "scope-far",
            application_type: "SAP_ABAP",
            credential_databases: &[],
            database_arn: ssm_sap_database_arn(FAR_REGION, "scope-far-source", "HDB"),
            held: false,
        },
        // Another far Region, so the row above is not the only Region the rule is read
        // off.
        Case {
            name: "an ssm-sap database ARN of a third Region",
            application_id: "scope-far-again",
            application_type: "SAP_ABAP",
            credential_databases: &[],
            database_arn: ssm_sap_database_arn("ap-southeast-2", "scope-far-source", "TNT2"),
            held: false,
        },
        // A Region whose name differs from the registering one in a single character: a
        // Region is matched as a whole, not by the prefix it shares with another.
        Case {
            name: "an ssm-sap database ARN of the neighbouring Region",
            application_id: "scope-neighbour",
            application_type: "SAP_ABAP",
            credential_databases: &[],
            database_arn: ssm_sap_database_arn("us-east-2", "scope-far-source", "TNT3"),
            held: false,
        },
        // Another service's ARN, whose resource field is `:`-separated: the second branch
        // of the modelled `SsmSapArn` pattern, and a database this store holds nothing
        // else of.
        Case {
            name: "another service's database ARN of the registering Region, colon-separated",
            application_id: "scope-rds-home",
            application_type: "SAP_ABAP",
            credential_databases: &[],
            database_arn: format!("arn:aws:rds:{REGION}:{ACCOUNT}:db:sap-prd"),
            held: true,
        },
        Case {
            name: "another service's database ARN of another Region, colon-separated",
            application_id: "scope-rds-far",
            application_type: "SAP_ABAP",
            credential_databases: &[],
            database_arn: format!("arn:aws:rds:{FAR_REGION}:{ACCOUNT}:db:sap-qas"),
            held: false,
        },
        // A third service, `/`-separated: whichever service minted the ARN, the Region it
        // embeds is the Region that holds the resource.
        Case {
            name: "another service's database ARN of another Region, slash-separated",
            application_id: "scope-ddb-far",
            application_type: "SAP_ABAP",
            credential_databases: &[],
            database_arn: format!("arn:aws:dynamodb:eu-central-1:{ACCOUNT}:table/sap-hdb"),
            held: false,
        },
        // An ARN with an EMPTY region field, which names a resource no Region scopes, so
        // no Region's endpoint is the wrong one for it.
        Case {
            name: "an ARN that embeds no Region at all",
            application_id: "scope-regionless",
            application_type: "SAP_ABAP",
            credential_databases: &[],
            database_arn: ssm_sap_database_arn("", "scope-global-source", "HDB"),
            held: true,
        },
        // The databases a registration names by credential are its own sub-resources,
        // minted in the Region it was registered in: a supplied ARN of another Region
        // takes none of them with it.
        Case {
            name: "a far-Region ARN beside databases named by credentials",
            application_id: "scope-credentials-far",
            application_type: "HANA",
            credential_databases: &["SYSTEMDB", "TNT1"],
            database_arn: ssm_sap_database_arn(FAR_REGION, "scope-far-source", "TNT4"),
            held: false,
        },
        Case {
            name: "a same-Region ARN beside databases named by credentials",
            application_id: "scope-credentials-home",
            application_type: "HANA",
            credential_databases: &["SYSTEMDB"],
            database_arn: ssm_sap_database_arn(REGION, "scope-home-source", "TNT5"),
            held: true,
        },
    ]
}

/// The `RegisterApplication` body naming `database_arn` as the application's SAP HANA
/// connection, and `credential_databases` as the databases its credentials reach.
fn registration(
    application_id: &str,
    application_type: &str,
    credential_databases: &[&str],
    database_arn: &str,
) -> Value {
    let mut body: Map<String, Value> = valid_registration(application_id, application_type)
        .as_object()
        .cloned()
        .expect("a registration body is a JSON object");
    if !credential_databases.is_empty() {
        body.insert("Credentials".into(), credentials(credential_databases));
    }
    body.insert("DatabaseArn".into(), json!(database_arn));
    Value::Object(body)
}

/// The `RegisterApplication` body for `case`.
fn case_registration(case: &Case) -> Value {
    registration(
        case.application_id,
        case.application_type,
        case.credential_databases,
        &case.database_arn,
    )
}

/// Register `body` at `region`'s endpoint, asserting the registration itself was accepted.
async fn register(emulator: &Emulator, case: &str, region: &str, body: Value) {
    let reply = emulator
        .send_in_region(region, "/register-application", body)
        .await;
    assert_eq!(
        reply.status, 200,
        "case {case:?}: expected 200 from RegisterApplication, got {reply:?}"
    );
}

/// The ARNs `ListDatabases` reports at `region`'s endpoint, narrowed to `application_id`
/// when the caller names one and over every registration of the Region when it does not.
async fn reported_arns(
    emulator: &Emulator,
    case: &str,
    region: &str,
    application_id: Option<&str>,
) -> BTreeSet<String> {
    let body = match application_id {
        Some(application_id) => json!({"ApplicationId": application_id, "MaxResults": 50}),
        None => json!({"MaxResults": 50}),
    };
    let reply = emulator
        .send_in_region(region, "/list-databases", body)
        .await;
    assert_eq!(
        reply.status, 200,
        "case {case:?}: expected 200 from ListDatabases, got {reply:?}"
    );
    listed(&reply)
        .into_iter()
        .filter_map(|summary| summary.arn)
        .collect()
}

/// `DeleteResourcePermission` for `resource` at `region`'s endpoint, narrowing by nothing.
async fn delete_permission(emulator: &Emulator, region: &str, resource: &str) -> Reply {
    emulator
        .send_in_region(
            region,
            "/delete-resource-permission",
            json!({"ResourceArn": resource}),
        )
        .await
}

/// Look at `GetApplication` until `application_id` reports `ACTIVATED` at `region`'s
/// endpoint, which is the outcome the clock owes a registration whose discovery succeeded.
async fn wait_until_activated(emulator: &Emulator, case: &str, region: &str, application_id: &str) {
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        let reply = emulator
            .send_in_region(
                region,
                "/get-application",
                json!({"ApplicationId": application_id}),
            )
            .await;
        let status = reply
            .member("Application")
            .and_then(|application| application.get("Status").cloned())
            .and_then(|status| status.as_str().map(str::to_string));
        if status.as_deref() == Some(ACTIVATED) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected {application_id} to reach {ACTIVATED}, last read {reply:?}"
        );
        tokio::time::sleep(POLL_PAUSE).await;
    }
}

/// Look at `ListDatabases` until the ARNs reported for `application_id` are `wanted`.
async fn wait_until_databases_are(
    emulator: &Emulator,
    case: &str,
    region: &str,
    application_id: &str,
    wanted: &BTreeSet<String>,
) {
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        let reported = reported_arns(emulator, case, region, Some(application_id)).await;
        if &reported == wanted {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected ListDatabases to report {wanted:?}, got {reported:?}"
        );
        tokio::time::sleep(POLL_PAUSE).await;
    }
}

/// RULE: the database a registration names by ARN is a database of the Region the
/// registration was made in only when the ARN embeds that Region or none at all — so an
/// ARN of another Region is reported by no listing of this one and resolves in none of the
/// calls that take a resource ARN, while the databases the registration named by credential
/// are unaffected.
#[tokio::test]
async fn a_supplied_database_arn_names_a_database_only_in_the_region_it_embeds() {
    let emulator = Emulator::new();
    let action = PERMISSION_ACTION_TYPE_VALUES[0];
    let source = ssm_sap_database_arn(REGION, "scope-source", "HDB");
    let tags = [("env".to_string(), "prod".to_string())];

    for case in cases() {
        register(&emulator, case.name, REGION, case_registration(&case)).await;

        // What this Region holds: the supplied ARN only when it names a database here.
        let expected = case.expected_arns();
        let reported = reported_arns(&emulator, case.name, REGION, Some(case.application_id)).await;
        assert_eq!(
            reported, expected,
            "case {:?}: expected ListDatabases to report {expected:?}, got {reported:?}",
            case.name
        );

        // The database-scoped resource-permission calls: all three resolve the target the
        // one way, so all three answer the same about this ARN.
        let put = put_in_region(&emulator, REGION, &case.database_arn, action, &source).await;
        let read = get_in_region(&emulator, REGION, &case.database_arn, None).await;
        if case.held {
            let granted = BTreeSet::from([source.clone()]);
            assert_policy_grants(
                &policy(&put, case.name),
                &case.database_arn,
                action,
                &granted,
                case.name,
            );
            assert_policy_grants(
                &policy(&read, case.name),
                &case.database_arn,
                action,
                &granted,
                case.name,
            );
            let revoked = delete_permission(&emulator, REGION, &case.database_arn).await;
            assert_eq!(
                revoked.status, 200,
                "case {:?}: expected 200 from DeleteResourcePermission, got {revoked:?}",
                case.name
            );
        } else {
            assert_invalid_database_arn(
                &put,
                Some(RESOURCE_ARN_MEMBER),
                &case.database_arn,
                case.name,
            );
            assert_invalid_database_arn(&read, None, &case.database_arn, case.name);
            assert_invalid_database_arn(
                &delete_permission(&emulator, REGION, &case.database_arn).await,
                None,
                &case.database_arn,
                case.name,
            );
        }

        // The ARN-keyed tagging calls resolve the ARN against the resources this Region
        // holds too, so they answer the same about it.
        let tagged = tag_in_region(&emulator, REGION, &case.database_arn, &tags).await;
        let listed_tags = list_tags_in_region(&emulator, REGION, &case.database_arn).await;
        let untagged =
            untag_in_region(&emulator, REGION, &case.database_arn, &["env".to_string()]).await;
        if case.held {
            for (call, reply) in [
                ("TagResource", &tagged),
                ("ListTagsForResource", &listed_tags),
                ("UntagResource", &untagged),
            ] {
                assert_eq!(
                    reply.status, 200,
                    "case {:?}: expected 200 from {call}, got {reply:?}",
                    case.name
                );
            }
            let held = tag_pairs(listed_tags.member("tags"));
            let expected_tags: BTreeMap<String, String> = tags.iter().cloned().collect();
            assert_eq!(
                held, expected_tags,
                "case {:?}: expected the tags {expected_tags:?} on the database, got {held:?}",
                case.name
            );
        } else {
            assert_not_found(&tagged, &case.database_arn, case.name);
            assert_not_found(&listed_tags, &case.database_arn, case.name);
            assert_not_found(&untagged, &case.database_arn, case.name);
        }

        // Nothing the calls above did changed which databases this Region holds: a
        // refusal wrote nothing, and a tag or a grant is not a database.
        let again = reported_arns(&emulator, case.name, REGION, Some(case.application_id)).await;
        assert_eq!(
            again, expected,
            "case {:?}: expected the databases to stay {expected:?}, got {again:?}",
            case.name
        );
    }
}

/// RULE: the Region an ARN embeds is the Region whose endpoint holds the resource it
/// names, so the two endpoints AGREE about one ARN: the endpoint of the Region it spells
/// resolves it once a registration there names it, and every other endpoint resolves it in
/// no call, whichever endpoint the registration naming it was made at.
#[tokio::test]
async fn the_two_endpoints_agree_about_one_database_arn() {
    let emulator = Emulator::new();
    let action = PERMISSION_ACTION_TYPE_VALUES[0];
    let source = ssm_sap_database_arn(REGION, "scope-source", "HDB");
    // The ARN of a database of the FAR Region, named by a registration made at the NEAR
    // Region's endpoint.
    let target = ssm_sap_database_arn(FAR_REGION, "scope-shared-source", "HDB");

    let near = "named at the near endpoint";
    register(
        &emulator,
        near,
        REGION,
        registration("scope-shared", "SAP_ABAP", &[], &target),
    )
    .await;

    // Neither endpoint holds it: the Region whose endpoint took the registration does not
    // because the ARN names another Region's resource, and the Region the ARN names does
    // not because nothing is registered there at all.
    for region in [REGION, FAR_REGION] {
        let case = format!("{near}, presented at {region}");
        // The ARN is reported by NO listing of either Region: at the far endpoint nothing
        // is registered at all yet, so the unnarrowed listing is what both are asked.
        let reported = reported_arns(&emulator, &case, region, None).await;
        assert!(
            !reported.contains(&target),
            "case {case:?}: expected no listing to report {target:?}, got {reported:?}"
        );
        assert_invalid_database_arn(
            &put_in_region(&emulator, region, &target, action, &source).await,
            Some(RESOURCE_ARN_MEMBER),
            &target,
            &case,
        );
        assert_invalid_database_arn(
            &get_in_region(&emulator, region, &target, None).await,
            None,
            &target,
            &case,
        );
        assert_not_found(
            &list_tags_in_region(&emulator, region, &target).await,
            &target,
            &case,
        );
    }

    // The same ARN named by a registration made at the endpoint of the Region it spells
    // IS that Region's database: an application id in use in one Region is free in every
    // other, so this is the same id registered there.
    let far = "named at the far endpoint";
    register(
        &emulator,
        far,
        FAR_REGION,
        registration("scope-shared", "SAP_ABAP", &[], &target),
    )
    .await;

    let reported = reported_arns(&emulator, far, FAR_REGION, Some("scope-shared")).await;
    assert!(
        reported.contains(&target),
        "case {far:?}: expected the listing at {FAR_REGION} to report {target:?}, got {reported:?}"
    );
    let granted = BTreeSet::from([source.clone()]);
    let put = put_in_region(&emulator, FAR_REGION, &target, action, &source).await;
    assert_policy_grants(&policy(&put, far), &target, action, &granted, far);
    let read = get_in_region(&emulator, FAR_REGION, &target, None).await;
    assert_policy_grants(&policy(&read, far), &target, action, &granted, far);

    // And the endpoint that is not the ARN's still resolves nothing for it, so the grant
    // sits in the one partition the ARN belongs to.
    let elsewhere = format!("{far}, read at {REGION}");
    assert_invalid_database_arn(
        &get_in_region(&emulator, REGION, &target, None).await,
        None,
        &target,
        &elsewhere,
    );
    assert_not_found(
        &list_tags_in_region(&emulator, REGION, &target).await,
        &target,
        &elsewhere,
    );
}

/// RULE: the same reading applies to the ARN an UPDATE supplies — `UpdateApplicationSettings`
/// REPLACES the application's SAP HANA connection, so once the update falls due the
/// database it named is held only if its ARN embeds this Region, and the database the
/// registration had named is no longer one of this Region's resources.
#[tokio::test]
async fn an_update_naming_a_far_region_database_arn_leaves_this_region_holding_neither() {
    let emulator = Emulator::new();
    let action = PERMISSION_ACTION_TYPE_VALUES[0];
    let source = ssm_sap_database_arn(REGION, "scope-source", "HDB");
    let registered = ssm_sap_database_arn(REGION, "scope-update-source", "TNT1");
    let replacement = ssm_sap_database_arn(FAR_REGION, "scope-update-source", "TNT2");
    let case = "an update replacing a near-Region connection with a far-Region one";

    register(
        &emulator,
        case,
        REGION,
        registration("scope-update", "HANA", &["SYSTEMDB"], &registered),
    )
    .await;
    // An update is only accepted once the registration it changes has settled.
    wait_until_activated(&emulator, case, REGION, "scope-update").await;

    // The connection the registration named is this Region's database, so it resolves.
    let put = put_in_region(&emulator, REGION, &registered, action, &source).await;
    assert_policy_grants(
        &policy(&put, case),
        &registered,
        action,
        &BTreeSet::from([source.clone()]),
        case,
    );

    let update = emulator
        .send_in_region(
            REGION,
            "/update-application-settings",
            json!({"ApplicationId": "scope-update", "DatabaseArn": replacement}),
        )
        .await;
    assert_eq!(
        update.status, 200,
        "case {case:?}: expected 200 from UpdateApplicationSettings, got {update:?}"
    );

    // Once the update falls due this Region holds neither ARN: the replaced one is no
    // longer named, and the replacement names a database of another Region.
    let expected = BTreeSet::from([ssm_sap_database_arn(REGION, "scope-update", "SYSTEMDB")]);
    wait_until_databases_are(&emulator, case, REGION, "scope-update", &expected).await;
    for arn in [&registered, &replacement] {
        let case = format!("{case}, for {arn}");
        assert_invalid_database_arn(
            &put_in_region(&emulator, REGION, arn, action, &source).await,
            Some(RESOURCE_ARN_MEMBER),
            arn,
            &case,
        );
        assert_invalid_database_arn(
            &get_in_region(&emulator, REGION, arn, None).await,
            None,
            arn,
            &case,
        );
        assert_not_found(
            &tag_in_region(&emulator, REGION, arn, &[("env".to_string(), "prod".to_string())])
                .await,
            arn,
            &case,
        );
    }
}
