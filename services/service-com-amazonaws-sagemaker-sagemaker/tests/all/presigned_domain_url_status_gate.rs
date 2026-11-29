// SPDX-License-Identifier: CC0-1.0

//! End-to-end wire tests for the DOMAIN-STATUS gate of `CreatePresignedDomainUrl`: which
//! `DomainStatus` a Studio sign-in URL is minted from, and the sentence the call is refused
//! with for every other one.
//!
//! Every case goes over the wire (`POST /` with `X-Amz-Target: SageMaker.<Op>`,
//! `awsJson1_1`) through the same `MultiServiceRouter` the production router uses, on the
//! shared `Emulator` harness in `inference_deployment_lifecycle`, so what is asserted is
//! what a real SDK client gets.
//!
//! The RULE under test: the URL signs its holder in to the apps and the file system of the
//! domain, which exist once the domain has been provisioned and still exist for a domain
//! whose last update failed, so the mint is served for exactly those two members of
//! `DomainStatus` and refused for every other one with HTTP 400 `ValidationException` —
//! the operation models only `ResourceNotFound`
//! (`smithy_query(query="operation", operation="CreatePresignedDomainUrl")`), so a
//! lifecycle refusal travels as the service-common class. The refusal's sentence is fixed
//! text whose only variable part is the status the domain is in NOW, read from state, and
//! it names no ARN, no Region and no account: the caller already addressed the domain.
//!
//! The table walks the whole modelled `DomainStatus` catalogue
//! (`smithy_query(query="shape", shape="DomainStatus")`: `Deleting | Failed | InService |
//! Pending | Updating | Update_Failed | Delete_Failed`), so no status is left untested, and
//! each row is driven by writing the status into the store and holding any instant the clock
//! would owe well ahead — nothing here sleeps for a span or asserts on elapsed time.

use std::time::SystemTime;

use serde_json::json;
use service_com_amazonaws_sagemaker_sagemaker::ops::types::DOMAIN_STATUS_VALUES;
use service_com_amazonaws_sagemaker_sagemaker::state::{
    ComAmazonawsSagemakerSagemakerState, DOMAIN_STATUS_IN_SERVICE, DOMAIN_STATUS_UPDATE_FAILED,
};

use crate::inference_deployment_lifecycle::{error_code, message, str_field, Emulator};
use crate::studio_user_profiles::{seed_studio_domain, SETTLE_DEADLINE};

/// The error code an unmodelled refusal of this operation travels as.
const VALIDATION: &str = "ValidationException";

/// The whole sentence a domain that cannot sign anybody in is refused with. A literal on
/// purpose: this suite pins the wording rather than asking the implementation what it is,
/// and the only variable part is the status the domain is in now.
fn must_be_in_service(status: &str) -> String {
    format!("Domain must be in either InService or Update_Failed state and not in: {status}")
}

/// RULE: a presigned Studio domain URL is minted only for a domain whose apps and file
/// system exist — the provisioned domain and the one whose last update failed — and the call
/// against a domain in any other modelled `DomainStatus` is refused HTTP 400
/// `ValidationException` with the fixed sentence of that error class carrying the domain's
/// CURRENT status as its only variable part.
#[tokio::test]
async fn the_presigned_domain_url_gate_names_the_status_the_domain_is_in() {
    // The statuses a URL is served from, stated once here beside the refusal's own wording
    // so the two cannot disagree.
    let signing_in = [DOMAIN_STATUS_IN_SERVICE, DOMAIN_STATUS_UPDATE_FAILED];
    // Every member of the modelled catalogue is a row, including the ones no scenario cites
    // (`Updating`, `Failed`, `Deleting`, `Delete_Failed`).
    assert!(
        DOMAIN_STATUS_VALUES.len() >= 7,
        "the modelled DomainStatus catalogue must be the one this table walks, got \
         {DOMAIN_STATUS_VALUES:?}"
    );

    for region in ["us-east-1", "eu-west-1"] {
        for status in DOMAIN_STATUS_VALUES {
            let case = format!("{region}/{status}");
            let emulator = Emulator::new();
            let domain_id = "d-gate";
            let profile = "researcher";
            seed_studio_domain(&emulator, region, domain_id);

            // The profile the URL would sign its holder in AS, created before the domain is
            // put in the status the row weighs, so a refusal cannot be mistaken for "no such
            // profile".
            let (http, created) = emulator
                .call_in(
                    region,
                    "CreateUserProfile",
                    &json!({ "DomainId": domain_id, "UserProfileName": profile }),
                )
                .await;
            assert_eq!(
                http, 200,
                "case {case}: CreateUserProfile must succeed, got {http} with {created}"
            );

            // The domain is put in the row's status with every instant the clock would owe
            // held well ahead, so what the gate weighs is that status rather than a race
            // with a transition.
            {
                let store = emulator
                    .engine
                    .state::<ComAmazonawsSagemakerSagemakerState>();
                let mut store = store.lock();
                let domain = store
                    .domains
                    .get_mut(domain_id)
                    .unwrap_or_else(|| panic!("case {case}: the seeded domain is in the store"));
                domain.status = (*status).to_string();
                domain.in_service_due_at = SystemTime::now() + SETTLE_DEADLINE;
                domain.removal_due_at = None;
            }

            let request = json!({ "DomainId": domain_id, "UserProfileName": profile });
            let (http, answered) = emulator
                .call_in(region, "CreatePresignedDomainUrl", &request)
                .await;

            if signing_in.contains(status) {
                assert_eq!(
                    http, 200,
                    "case {case}: a domain whose apps exist must mint a URL, got {http} with \
                     {answered}"
                );
                let url = str_field(&answered, "AuthorizedUrl");
                assert!(
                    url.starts_with("http"),
                    "case {case}: the minted URL must be one a client can fetch, got {url:?}"
                );
                continue;
            }

            assert_eq!(
                (http, error_code(&answered).as_str()),
                (400, VALIDATION),
                "case {case}: a domain that cannot sign anybody in must be refused, got {http} \
                 with {answered}"
            );
            assert_eq!(
                message(&answered),
                must_be_in_service(status),
                "case {case}: expected {:?}, got {:?}",
                must_be_in_service(status),
                message(&answered)
            );
            // The sentence addresses the domain by its status alone: no ARN, no Region and
            // no account id travels in it.
            for leaked in [
                "arn:aws:sagemaker",
                region,
                crate::inference_deployment_lifecycle::ACCOUNT,
            ] {
                assert!(
                    !message(&answered).contains(leaked),
                    "case {case}: the refusal must not name {leaked:?}, got {:?}",
                    message(&answered)
                );
            }
        }
    }
}
