// SPDX-License-Identifier: CC0-1.0

//! The `AppInstanceAdmin` role across TWO services, for the one Chime SDK Messaging read
//! that is scoped to ANOTHER identity: `ListChannelMembershipsForAppInstanceUser`.
//!
//! The rule under test: the model states on that operation that only an `AppInstanceAdmin`
//! may call it with a user ARN that is not its own, and the only identities that hold the
//! role are the ones Chime SDK Identity promoted with `CreateAppInstanceAdmin`. So the
//! promoted identity is served another identity's memberships — the same rows that
//! identity is served for itself — and every unpromoted role is refused, including a
//! channel's own creator and first moderator.
//!
//! This suite needs BOTH services on one engine: the promotion is written by one crate and
//! judged by another. The messaging crate's own
//! `memberships_for_app_instance_user` suite can only reach the refusal half, because
//! nothing in that crate can grant the role.

use serde_json::json;

use crate::chime_app_instance_admin_authorization::{
    IDENTITY_HOST, MESSAGING_HOST, Reply, build_identity_and_messaging_router, call,
};
use crate::cloudfront_key_value_store_handshake::segment as encode;

/// `ListChannelMembershipsForAppInstanceUser` is bound to `GET
/// /channels?scope=app-instance-user-memberships`, with the identity it reports for in the
/// query string.
fn memberships_path(user: Option<&str>) -> String {
    let mut path = String::from("/channels?scope=app-instance-user-memberships");
    if let Some(user) = user {
        path.push_str("&app-instance-user-arn=");
        path.push_str(&encode(user));
    }
    path
}

/// The channel ARNs one answer reports, in the order it reported them.
fn listed_channels(reply: &Reply) -> Vec<String> {
    reply.body["ChannelMemberships"]
        .as_array()
        .map(|rows| {
            rows.iter()
                .filter_map(|row| row["ChannelSummary"]["ChannelArn"].as_str())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

#[tokio::test]
async fn only_a_promoted_identity_reads_another_identitys_channel_memberships() {
    let router = build_identity_and_messaging_router();

    // Chime SDK Identity: one app instance and three identities under it.
    let created = call(
        &router,
        IDENTITY_HOST,
        None,
        "POST",
        "/app-instances",
        Some(json!({ "Name": "membership-crossing", "ClientRequestToken": "instance-token" })),
    )
    .await;
    assert_eq!(
        created.status, 201,
        "CreateAppInstance must answer 201, got {} {:?}",
        created.status, created.body
    );
    let app_instance = created.body["AppInstanceArn"]
        .as_str()
        .expect("CreateAppInstance returns an AppInstanceArn")
        .to_string();

    let mut users = Vec::new();
    for user_id in ["admin", "creator", "joiner"] {
        let user = call(
            &router,
            IDENTITY_HOST,
            None,
            "POST",
            "/app-instance-users",
            Some(json!({
                "AppInstanceArn": app_instance,
                "AppInstanceUserId": user_id,
                "Name": user_id,
                "ClientRequestToken": format!("user-token-{user_id}"),
            })),
        )
        .await;
        assert_eq!(
            user.status, 201,
            "CreateAppInstanceUser({user_id}) must answer 201, got {} {:?}",
            user.status, user.body
        );
        users.push(
            user.body["AppInstanceUserArn"]
                .as_str()
                .expect("CreateAppInstanceUser returns an AppInstanceUserArn")
                .to_string(),
        );
    }
    let (admin, creator, joiner) = (users[0].clone(), users[1].clone(), users[2].clone());

    // Chime SDK Messaging: two channels created by `creator`, one of which `joiner` is a
    // member of — so the two identities have DIFFERENT membership sets and an answer
    // cannot pass by reporting every channel.
    let mut channels = Vec::new();
    for (name, privacy) in [("joined", "PRIVATE"), ("creator-only", "PUBLIC")] {
        let channel = call(
            &router,
            MESSAGING_HOST,
            Some(&creator),
            "POST",
            "/channels",
            Some(json!({
                "AppInstanceArn": app_instance,
                "Name": name,
                "Privacy": privacy,
                "ClientRequestToken": format!("channel-token-{name}"),
            })),
        )
        .await;
        assert_eq!(
            channel.status, 201,
            "CreateChannel({name}) must answer 201, got {} {:?}",
            channel.status, channel.body
        );
        channels.push(
            channel.body["ChannelArn"]
                .as_str()
                .expect("CreateChannel returns a ChannelArn")
                .to_string(),
        );
    }
    let (joined_channel, creator_only_channel) = (channels[0].clone(), channels[1].clone());

    let added = call(
        &router,
        MESSAGING_HOST,
        Some(&creator),
        "POST",
        &format!("/channels/{}/memberships", encode(&joined_channel)),
        Some(json!({ "MemberArn": joiner, "Type": "DEFAULT" })),
    )
    .await;
    assert_eq!(
        added.status, 201,
        "CreateChannelMembership must answer 201, got {} {:?}",
        added.status, added.body
    );

    // Before any promotion, NO identity may read another's memberships — not the channel's
    // creator and first moderator, and not the identity about to be promoted.
    for (label, bearer) in [
        ("the channel's creator, its first moderator", creator.clone()),
        ("the identity about to be promoted", admin.clone()),
    ] {
        let refused = call(
            &router,
            MESSAGING_HOST,
            Some(&bearer),
            "GET",
            &memberships_path(Some(&joiner)),
            None,
        )
        .await;
        assert_eq!(
            refused.status, 403,
            "case {label:?}: reading another identity's memberships before any promotion \
             must answer 403, got {} {:?}",
            refused.status, refused.body
        );
        assert_eq!(
            refused.error_code(),
            "ForbiddenException",
            "case {label:?}: wrong error code, body {:?}",
            refused.body
        );
    }

    // Chime SDK Identity promotes ONE of them.
    let promoted = call(
        &router,
        IDENTITY_HOST,
        None,
        "POST",
        &format!("/app-instances/{}/admins", encode(&app_instance)),
        Some(json!({ "AppInstanceAdminArn": admin })),
    )
    .await;
    assert_eq!(
        promoted.status, 201,
        "CreateAppInstanceAdmin must answer 201, got {} {:?}",
        promoted.status, promoted.body
    );

    // The promoted identity now reads either identity's memberships, and what it reads is
    // that identity's own set: the joiner belongs to one channel and the creator to both.
    for (label, about, expected) in [
        (
            "the identity that joined one channel",
            joiner.clone(),
            vec![joined_channel.clone()],
        ),
        (
            "the identity that created both channels",
            creator.clone(),
            {
                let mut both = vec![joined_channel.clone(), creator_only_channel.clone()];
                both.sort();
                both
            },
        ),
    ] {
        let as_admin = call(
            &router,
            MESSAGING_HOST,
            Some(&admin),
            "GET",
            &memberships_path(Some(&about)),
            None,
        )
        .await;
        assert_eq!(
            as_admin.status, 200,
            "case {label:?}: an administrator must be served that identity's memberships, \
             got {} {:?}",
            as_admin.status, as_admin.body
        );
        assert_eq!(
            listed_channels(&as_admin),
            expected,
            "case {label:?}: wrong channels, body {:?}",
            as_admin.body
        );

        // The administrator reads exactly what that identity reads for ITSELF.
        let as_self = call(
            &router,
            MESSAGING_HOST,
            Some(&about),
            "GET",
            &memberships_path(None),
            None,
        )
        .await;
        assert_eq!(
            listed_channels(&as_self),
            expected,
            "case {label:?}: the identity's own answer must agree with the administrator's, \
             body {:?}",
            as_self.body
        );
    }

    // A promotion of ANOTHER identity serves nobody else: the creator is still refused.
    let still_refused = call(
        &router,
        MESSAGING_HOST,
        Some(&creator),
        "GET",
        &memberships_path(Some(&joiner)),
        None,
    )
    .await;
    assert_eq!(
        still_refused.status, 403,
        "case {:?}: a promotion of another identity must not serve this one, got {} {:?}",
        "the channel's creator after the promotion", still_refused.status, still_refused.body
    );
}
