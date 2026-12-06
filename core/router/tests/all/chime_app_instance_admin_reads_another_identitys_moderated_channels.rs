// SPDX-License-Identifier: CC0-1.0

//! The `AppInstanceAdmin` role across TWO services, for the Chime SDK Messaging read that
//! reports the channels ONE identity MODERATES:
//! `ListChannelsModeratedByAppInstanceUser`.
//!
//! The rule under test: the model states on that operation that only an `AppInstanceAdmin`
//! may call it with a user ARN that is not its own, and the only identities that hold the
//! role are the ones Chime SDK Identity promoted with `CreateAppInstanceAdmin`. So the
//! promoted identity is served another identity's moderated channels — the same rows that
//! identity is served for itself — and every unpromoted role is refused, including a
//! channel's own creator and first moderator.
//!
//! This suite needs BOTH services on one engine: the promotion is written by one crate and
//! judged by another. The messaging crate's own
//! `moderated_channels_for_app_instance_user` suite can only reach the refusal half,
//! because nothing in that crate can grant the role.

use serde_json::json;

use crate::chime_app_instance_admin_authorization::{
    IDENTITY_HOST, MESSAGING_HOST, Reply, build_identity_and_messaging_router, call,
};
use crate::cloudfront_key_value_store_handshake::segment as encode;

/// `ListChannelsModeratedByAppInstanceUser` is bound to `GET
/// /channels?scope=app-instance-user-moderated-channels`, with the identity it reports for
/// in the query string.
fn moderated_path(user: Option<&str>) -> String {
    let mut path = String::from("/channels?scope=app-instance-user-moderated-channels");
    if let Some(user) = user {
        path.push_str("&app-instance-user-arn=");
        path.push_str(&encode(user));
    }
    path
}

/// The channel ARNs one answer reports, in the order it reported them.
fn listed_channels(reply: &Reply) -> Vec<String> {
    reply.body["Channels"]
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
async fn only_a_promoted_identity_reads_another_identitys_moderated_channels() {
    let router = build_identity_and_messaging_router();

    // Chime SDK Identity: one app instance and three identities under it.
    let created = call(
        &router,
        IDENTITY_HOST,
        None,
        "POST",
        "/app-instances",
        Some(json!({ "Name": "moderation-crossing", "ClientRequestToken": "instance-token" })),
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
    for user_id in ["admin", "creator", "deputy"] {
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
    let (admin, creator, deputy) = (users[0].clone(), users[1].clone(), users[2].clone());

    // Chime SDK Messaging: two channels created by `creator`, on ONE of which `deputy` was
    // promoted to moderator — so the two identities moderate DIFFERENT sets and an answer
    // cannot pass by reporting every channel.
    let mut channels = Vec::new();
    for (name, privacy) in [("moderated", "PRIVATE"), ("creator-only", "PUBLIC")] {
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
    let (moderated_channel, creator_only_channel) = (channels[0].clone(), channels[1].clone());

    let promoted_moderator = call(
        &router,
        MESSAGING_HOST,
        Some(&creator),
        "POST",
        &format!("/channels/{}/moderators", encode(&moderated_channel)),
        Some(json!({ "ChannelModeratorArn": deputy })),
    )
    .await;
    assert_eq!(
        promoted_moderator.status, 201,
        "CreateChannelModerator must answer 201, got {} {:?}",
        promoted_moderator.status, promoted_moderator.body
    );

    // Before any app-instance promotion, NO identity may read another's moderated channels
    // — not the channel's creator and first moderator, and not the identity about to be
    // promoted.
    for (label, bearer) in [
        ("the channel's creator, its first moderator", creator.clone()),
        ("the identity about to be promoted", admin.clone()),
    ] {
        let refused = call(
            &router,
            MESSAGING_HOST,
            Some(&bearer),
            "GET",
            &moderated_path(Some(&deputy)),
            None,
        )
        .await;
        assert_eq!(
            refused.status, 403,
            "case {label:?}: reading another identity's moderated channels before any \
             promotion must answer 403, got {} {:?}",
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

    // The promoted identity now reads either identity's moderated channels, and what it
    // reads is that identity's own set: the deputy moderates one channel and the creator
    // both.
    for (label, about, expected) in [
        (
            "the identity promoted on one channel",
            deputy.clone(),
            vec![moderated_channel.clone()],
        ),
        ("the identity that created both channels", creator.clone(), {
            let mut both = vec![moderated_channel.clone(), creator_only_channel.clone()];
            both.sort();
            both
        }),
    ] {
        let as_admin = call(
            &router,
            MESSAGING_HOST,
            Some(&admin),
            "GET",
            &moderated_path(Some(&about)),
            None,
        )
        .await;
        assert_eq!(
            as_admin.status, 200,
            "case {label:?}: an administrator must be served that identity's moderated \
             channels, got {} {:?}",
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
            &moderated_path(None),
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
        &moderated_path(Some(&deputy)),
        None,
    )
    .await;
    assert_eq!(
        still_refused.status, 403,
        "case {:?}: a promotion of another identity must not serve this one, got {} {:?}",
        "the channel's creator after the promotion", still_refused.status, still_refused.body
    );
}
