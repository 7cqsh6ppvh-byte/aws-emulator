// SPDX-License-Identifier: CC0-1.0

//! Every hop this crate makes into another emulated service is built by the ONE client
//! construction in `src/state/callback_client.rs`.
//!
//! The rule under test: a call this service makes to another service of the same emulator is
//! an AWS SDK client over the operation callback's own HTTP client and credentials,
//! addressed at `https://<that service's endpoint prefix>.<region>.amazonaws.com` — one
//! configuration, whichever service is asked — so the hop routes IN PROCESS and is answered
//! by the service that owns the resource, in the Region the asking call narrowed to.
//!
//! This crate makes two such hops, and each used to carry its own copy of that
//! configuration: `RegisterSubscriptionProvider` reads the provider access token out of the
//! secret its `SecretArn` names (Secrets Manager), and the discovery pass behind
//! `ListLinuxSubscriptionInstances` / `ListLinuxSubscriptions` reads the account's instance
//! and AMI inventory (Amazon EC2). This suite drives an operation from each, through the
//! shared construction, with the owner of the resource mounted beside this service on one
//! engine — so nothing here believes a resource exists unless its owner answered for it.
//!
//! The rows span what that one construction varies per call: the service asked and the
//! Region the hop is addressed in (the home Region the request is signed for, and another
//! Region). Nothing about the responses changes with this rule — the two copies configured
//! the same things the same way — so the suites that pin the credential verdict
//! (`tests/all/provider_credential_validation.rs`,
//! `tests/all/credential_lookup_region.rs`) and the discovered inventory
//! (`tests/all/discovery_from_ec2.rs`) stay exactly as they are; what this one adds is that
//! BOTH hops are driven once the construction is stated once.

use serde_json::json;

use crate::discovery_from_ec2::{reported_instance_ids, Fleet, ENABLED, OTHER_REGION, RHEL};
use crate::harness::{
    create_secret_in, get_provider, harness_with_secrets_manager, jwt, member, provider_arn,
    register, token_header, PENDING, RED_HAT, REGION,
};

/// A credential this service can use: the access token a `RedHat` registration needs is the
/// provider's offline token, a JSON Web Token whose payload declares the offline token type
/// (`SecretArn`: "the secret contains your Red Hat Offline token"). WHAT the value has to be
/// is `tests/all/provider_credential_validation.rs`'s rule; here every row holds the same
/// usable token, so a row can only be decided by whether the hop reached the secret at all.
fn offline_token() -> String {
    jwt(
        &token_header(),
        &json!({
            "typ": "Offline",
            "iss": "https://sso.example-provider.com/auth/realms/external",
            "scope": "offline_access",
        }),
        false,
    )
}

#[tokio::test]
async fn the_secrets_manager_hop_reaches_the_secret_in_each_region_it_is_addressed_at() {
    // The account holds ONE registration per source, so the second row addresses the
    // registration the first created and points it at its own secret — which is what
    // naming another secret does.
    for region in [REGION, OTHER_REGION] {
        let case = &format!("the credential hop addressed at {region}");
        let h = harness_with_secrets_manager();
        let secret_arn = create_secret_in(
            &h,
            region,
            "provider-offline-token",
            &json!({ "SecretString": offline_token() }),
        )
        .await;

        let reply = register(
            &h,
            &json!({ "SubscriptionProviderSource": RED_HAT, "SecretArn": secret_arn }),
        )
        .await;

        // The registration is taken only because the hop reached Secrets Manager in the
        // Region the `SecretArn` names and read a usable token out of the secret.
        let arn = provider_arn(&reply, case);
        assert_eq!(
            member(&reply, case, "SubscriptionProviderStatus"),
            Some(PENDING),
            "case {case:?}: the registration must be taken, got {:?}",
            reply.body
        );
        // Round trip: the created registration reads back through the read side, reporting
        // the very secret the hop resolved.
        let fetched = get_provider(&h, &arn).await;
        assert_eq!(
            member(&fetched, case, "SecretArn"),
            Some(secret_arn.as_str()),
            "case {case:?}: the registration must report the secret it was registered \
             with, got {:?}",
            fetched.body
        );
    }
}

#[tokio::test]
async fn the_ec2_hop_reaches_the_inventory_of_each_region_it_is_addressed_at() {
    let fleet = Fleet::new();
    let image_id = fleet.publish_image(RHEL);
    // The instances are EC2's, launched through EC2 itself, so they exist only because
    // their owner answered for them.
    let mut expected: Vec<String> = Vec::new();
    for region in [REGION, OTHER_REGION] {
        expected.extend(fleet.launch(region, &image_id, 1).await);
    }
    fleet.set_discovery(ENABLED, &[REGION, OTHER_REGION]).await;

    let case = "the inventory hop addressed at each discovered Region";
    let reply = fleet.instances(&json!({})).await;
    let mut reported = reported_instance_ids(&reply, case);
    reported.sort();
    expected.sort();

    assert_eq!(
        reported, expected,
        "case {case:?}: the discovered instances must be the ones EC2 answered for in \
         every discovered Region, got {reported:?}"
    );
}
