// SPDX-License-Identifier: CC0-1.0

//! The Amazon Web Services Sign-In session duration a role and a login profile each carry,
//! end to end over the awsQuery wire.
//!
//! RULE: `MaxSigninSessionDuration` is a setting of the record the request addresses — a
//! role (`Role$MaxSigninSessionDuration`) or an IAM user's login profile
//! (`LoginProfile$MaxSigninSessionDuration`) — which the create of that record puts in force
//! when it names one, the update replaces when it names one, and the update's
//! `ResetMaxSigninSessionDuration` returns "to its unset state, so that the existing
//! sign-in session behavior applies"; a record holding no value reports no member at all,
//! clearing a setting that is already unset has no effect, and a request that both names a
//! duration and asks for the reset "cannot" do both and is refused as an invalid input
//! parameter, changing nothing. A duration outside `maxSigninSessionDurationType`'s
//! published range is refused before the operation runs, and a service-linked role's
//! duration cannot be set or reset at all.
//!
//! No single recorded request is the specification, so each suite here is a TABLE whose
//! rows differ along what the rule generalises over: the record the setting lives on (role,
//! login profile), the duration across the published range (each bound, one inside each
//! bound, a middle value) and past each bound, whether the create named one, and whether
//! the update sets, resets, does both or does neither. The awsQuery harness (router, call,
//! element, elements, error_code) is the one `tests/all/user_lifecycle.rs` owns and every
//! suite in this crate shares.

use smithy_server_runtime::MultiServiceRouter;

use crate::user_lifecycle::{call, element, elements, error_code, router};

/// The trust policy every role this suite creates carries: an IAM policy document, which is
/// all `CreateRole` asks of one.
const TRUST_POLICY: &str = r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Principal":{"Service":"dlm.amazonaws.com"},"Action":"sts:AssumeRole"}]}"#;

/// The password every login profile this suite creates carries. The account this suite runs
/// against sets no password policy, so any admitted text serves; it is never reported back.
const PASSWORD: &str = "S3cret-signin-duration";

/// The floor of `maxSigninSessionDurationType`'s published range, 3600..7776000
/// (`smithy_query(query="operation", operation="UpdateRole")`) — one hour.
const MIN_SIGNIN_SESSION_DURATION: i32 = 3_600;

/// The ceiling of that published range — ninety days. See [`MIN_SIGNIN_SESSION_DURATION`].
const MAX_SIGNIN_SESSION_DURATION: i32 = 7_776_000;

/// Durations spanning the published range: each bound, one inside each bound, and a middle
/// value no bound and no default can be confused with.
const IN_RANGE_DURATIONS: &[i32] = &[
    MIN_SIGNIN_SESSION_DURATION,
    MIN_SIGNIN_SESSION_DURATION + 1,
    86_400,
    MAX_SIGNIN_SESSION_DURATION - 1,
    MAX_SIGNIN_SESSION_DURATION,
];

/// The values one past each published bound: the nearest value on the refused side of each,
/// so the bound itself is what is tested rather than some distant number.
const OUT_OF_RANGE_DURATIONS: &[i32] = &[
    MIN_SIGNIN_SESSION_DURATION - 1,
    MAX_SIGNIN_SESSION_DURATION + 1,
];

/// The one sentence a request that both names a duration and asks for its reset is refused
/// with, which names the two members and quotes nothing of the request.
const CONFLICT_MESSAGE: &str = "You cannot set ResetMaxSigninSessionDuration to true and \
                                specify MaxSigninSessionDuration in the same request.";

// ---------------------------------------------------------------------------
// The two records the setting lives on, driven through the same rule
// ---------------------------------------------------------------------------

/// Which record a row's setting lives on: the operations that create, update and read it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Record {
    /// A role: `CreateRole`, `UpdateRole`, `GetRole`.
    Role,
    /// An IAM user's login profile: `CreateLoginProfile`, `UpdateLoginProfile`,
    /// `GetLoginProfile`.
    LoginProfile,
}

impl Record {
    /// Both records, so every suite below runs the same rule over each.
    const ALL: &'static [Self] = &[Self::Role, Self::LoginProfile];

    /// Create the record named `name`, with `duration` as its sign-in session duration when
    /// the row names one, and answer the create's own response.
    async fn create(
        self,
        router: &MultiServiceRouter,
        name: &str,
        duration: Option<i32>,
    ) -> (u16, String) {
        let spelled = duration.map(|seconds| seconds.to_string());
        match self {
            Self::Role => {
                let mut params: Vec<(&str, &str)> = vec![
                    ("RoleName", name),
                    ("AssumeRolePolicyDocument", TRUST_POLICY),
                ];
                if let Some(spelled) = spelled.as_deref() {
                    params.push(("MaxSigninSessionDuration", spelled));
                }
                call(router, "CreateRole", &params).await
            }
            Self::LoginProfile => {
                let (status, body) = call(router, "CreateUser", &[("UserName", name)]).await;
                assert_eq!(
                    status, 200,
                    "case {name:?}: the user the login profile belongs to must be created, \
                     got {status}: {body}"
                );
                let mut params: Vec<(&str, &str)> =
                    vec![("UserName", name), ("Password", PASSWORD)];
                if let Some(spelled) = spelled.as_deref() {
                    params.push(("MaxSigninSessionDuration", spelled));
                }
                call(router, "CreateLoginProfile", &params).await
            }
        }
    }

    /// One update of the record named `name`, carrying only what the row asks for.
    async fn update(
        self,
        router: &MultiServiceRouter,
        name: &str,
        duration: Option<i32>,
        reset: Option<bool>,
    ) -> (u16, String) {
        let spelled = duration.map(|seconds| seconds.to_string());
        let reset = reset.map(|asked| asked.to_string());
        let (action, key) = match self {
            Self::Role => ("UpdateRole", "RoleName"),
            Self::LoginProfile => ("UpdateLoginProfile", "UserName"),
        };
        let mut params: Vec<(&str, &str)> = vec![(key, name)];
        if let Some(spelled) = spelled.as_deref() {
            params.push(("MaxSigninSessionDuration", spelled));
        }
        if let Some(reset) = reset.as_deref() {
            params.push(("ResetMaxSigninSessionDuration", reset));
        }
        call(router, action, &params).await
    }

    /// What the read of the record named `name` reports for the setting: the value, or
    /// `None` when the record holds none and the member is absent.
    async fn read(self, router: &MultiServiceRouter, name: &str) -> Option<String> {
        let (action, key) = match self {
            Self::Role => ("GetRole", "RoleName"),
            Self::LoginProfile => ("GetLoginProfile", "UserName"),
        };
        let (status, body) = call(router, action, &[(key, name)]).await;
        assert_eq!(
            status, 200,
            "case {name:?}: {action} must succeed, got {status}: {body}"
        );
        let reported = elements(&body, "MaxSigninSessionDuration");
        assert!(
            reported.len() <= 1,
            "case {name:?}: the setting is one value, so at most one element is expected, \
             got {reported:?}: {body}"
        );
        reported.into_iter().next()
    }

    /// A name for the record of one row, drawn from the alphabet both `roleNameType` and
    /// `userNameType` admit.
    fn name(self, row: usize) -> String {
        match self {
            Self::Role => format!("SigninRole{row}"),
            Self::LoginProfile => format!("signin.user-{row}"),
        }
    }
}

// ---------------------------------------------------------------------------
// What the create puts in force
// ---------------------------------------------------------------------------

/// RULE: the create of a record puts the sign-in session duration it names in force, exactly
/// as sent, across the published range; a create naming none leaves the record holding none,
/// which the read reports by carrying no member at all.
#[tokio::test]
async fn a_create_puts_the_signin_session_duration_it_names_in_force() {
    let router = router();

    for record in Record::ALL {
        for (row, duration) in IN_RANGE_DURATIONS.iter().enumerate() {
            let name = record.name(row);
            let (status, body) = record.create(&router, &name, Some(*duration)).await;
            assert_eq!(
                status, 200,
                "case {record:?}/{duration}: the create must succeed, got {status}: {body}"
            );
            assert_eq!(
                element(&body, "MaxSigninSessionDuration"),
                duration.to_string(),
                "case {record:?}/{duration}: the create must report the duration it put in \
                 force, got {body}"
            );
            assert_eq!(
                record.read(&router, &name).await.as_deref(),
                Some(duration.to_string().as_str()),
                "case {record:?}/{duration}: the read must report the duration the create \
                 put in force"
            );
        }

        // A create naming none: the record holds no value, so no member is reported.
        let name = record.name(IN_RANGE_DURATIONS.len());
        let (status, body) = record.create(&router, &name, None).await;
        assert_eq!(
            status, 200,
            "case {record:?}/absent: the create must succeed, got {status}: {body}"
        );
        assert!(
            elements(&body, "MaxSigninSessionDuration").is_empty(),
            "case {record:?}/absent: a create naming no duration must report none, got {body}"
        );
        assert_eq!(
            record.read(&router, &name).await,
            None,
            "case {record:?}/absent: the read must report no duration either"
        );
    }
}

// ---------------------------------------------------------------------------
// What the update moves, and what the reset clears
// ---------------------------------------------------------------------------

/// RULE: an update naming a duration replaces whatever the record held; an update asking for
/// the reset leaves the record holding none; an update carrying neither leaves the setting as
/// it was; and clearing a setting that is already unset has no effect.
#[tokio::test]
async fn an_update_sets_the_duration_it_names_and_the_reset_clears_it() {
    let router = router();

    for record in Record::ALL {
        for (row, duration) in IN_RANGE_DURATIONS.iter().enumerate() {
            let name = record.name(row);
            let (status, body) = record.create(&router, &name, None).await;
            assert_eq!(
                status, 200,
                "case {record:?}/{duration}: the create must succeed, got {status}: {body}"
            );

            // Setting it on a record that held none.
            let (status, body) = record.update(&router, &name, Some(*duration), None).await;
            assert_eq!(
                status, 200,
                "case {record:?}/{duration}: the update must succeed, got {status}: {body}"
            );
            assert_eq!(
                record.read(&router, &name).await.as_deref(),
                Some(duration.to_string().as_str()),
                "case {record:?}/{duration}: the read must report what the update set"
            );

            // An update carrying neither member leaves it where it was.
            let (status, body) = record.update(&router, &name, None, None).await;
            assert_eq!(
                status, 200,
                "case {record:?}/{duration}: an update carrying neither member must be \
                 served, got {status}: {body}"
            );
            assert_eq!(
                record.read(&router, &name).await.as_deref(),
                Some(duration.to_string().as_str()),
                "case {record:?}/{duration}: a request that asks nothing must change nothing"
            );

            // An update spelling the flag `false` clears nothing either.
            let (status, body) = record.update(&router, &name, None, Some(false)).await;
            assert_eq!(
                status, 200,
                "case {record:?}/{duration}: the flag spelled false must be served, got \
                 {status}: {body}"
            );
            assert_eq!(
                record.read(&router, &name).await.as_deref(),
                Some(duration.to_string().as_str()),
                "case {record:?}/{duration}: the flag spelled false must clear nothing"
            );

            // Replacing it with another in-range value.
            let replacement = if *duration == MAX_SIGNIN_SESSION_DURATION {
                MIN_SIGNIN_SESSION_DURATION
            } else {
                MAX_SIGNIN_SESSION_DURATION
            };
            let (status, body) = record
                .update(&router, &name, Some(replacement), None)
                .await;
            assert_eq!(
                status, 200,
                "case {record:?}/{duration}: the replacement must succeed, got {status}: \
                 {body}"
            );
            assert_eq!(
                record.read(&router, &name).await.as_deref(),
                Some(replacement.to_string().as_str()),
                "case {record:?}/{duration}: the read must report the replacement"
            );

            // The reset returns the setting to its unset state, and a second reset of a
            // record already holding none is served and leaves it holding none.
            for attempt in ["the first reset", "the repeat reset"] {
                let (status, body) = record.update(&router, &name, None, Some(true)).await;
                assert_eq!(
                    status, 200,
                    "case {record:?}/{duration}/{attempt}: the reset must be served, got \
                     {status}: {body}"
                );
                assert_eq!(
                    record.read(&router, &name).await,
                    None,
                    "case {record:?}/{duration}/{attempt}: the reset must leave the record \
                     holding no duration"
                );
            }
        }
    }
}

// ---------------------------------------------------------------------------
// The request that asks for both
// ---------------------------------------------------------------------------

/// RULE: a request that both names a duration and sets the reset flag is refused as an
/// invalid input parameter — HTTP 400, awsQuery code `InvalidInput`, in the one sentence that
/// names the two members — and neither member takes effect.
#[tokio::test]
async fn naming_a_duration_and_asking_for_the_reset_at_once_is_refused() {
    let router = router();

    for record in Record::ALL {
        for (row, duration) in IN_RANGE_DURATIONS.iter().enumerate() {
            let name = record.name(row);
            let held = 7_200;
            let (status, body) = record.create(&router, &name, Some(held)).await;
            assert_eq!(
                status, 200,
                "case {record:?}/{duration}: the create must succeed, got {status}: {body}"
            );

            let (status, body) = record
                .update(&router, &name, Some(*duration), Some(true))
                .await;
            assert_eq!(
                status, 400,
                "case {record:?}/{duration}: expected the contradiction to be refused, got \
                 {status}: {body}"
            );
            assert_eq!(
                error_code(&body),
                "InvalidInput",
                "case {record:?}/{duration}: expected the modelled awsQuery code, got {body}"
            );
            assert_eq!(
                element(&body, "Message"),
                CONFLICT_MESSAGE,
                "case {record:?}/{duration}: expected the sentence naming both members, got \
                 {body}"
            );
            assert_eq!(
                record.read(&router, &name).await.as_deref(),
                Some(held.to_string().as_str()),
                "case {record:?}/{duration}: a refused request must change nothing"
            );
        }
    }
}

// ---------------------------------------------------------------------------
// The published range
// ---------------------------------------------------------------------------

/// RULE: a duration outside `maxSigninSessionDurationType`'s published range is refused
/// before the operation runs, on the create and on the update alike, and the record is left
/// exactly as it was.
#[tokio::test]
async fn a_duration_past_a_published_bound_is_refused_and_changes_nothing() {
    let router = router();

    for record in Record::ALL {
        for (row, duration) in OUT_OF_RANGE_DURATIONS.iter().enumerate() {
            // On the create: the record must not come into existence carrying it.
            let created = record.name(row);
            let (status, body) = record.create(&router, &created, Some(*duration)).await;
            assert_eq!(
                status, 400,
                "case {record:?}/create/{duration}: expected a value past the bound to be \
                 refused, got {status}: {body}"
            );

            // On the update: the record keeps the duration it already held.
            let held = 10_800;
            let updated = record.name(OUT_OF_RANGE_DURATIONS.len() + row);
            let (status, body) = record.create(&router, &updated, Some(held)).await;
            assert_eq!(
                status, 200,
                "case {record:?}/update/{duration}: the create must succeed, got {status}: \
                 {body}"
            );
            let (status, body) = record.update(&router, &updated, Some(*duration), None).await;
            assert_eq!(
                status, 400,
                "case {record:?}/update/{duration}: expected a value past the bound to be \
                 refused, got {status}: {body}"
            );
            assert_eq!(
                record.read(&router, &updated).await.as_deref(),
                Some(held.to_string().as_str()),
                "case {record:?}/update/{duration}: a refused update must change nothing"
            );
        }
    }
}

// ---------------------------------------------------------------------------
// The role whose service owns the setting
// ---------------------------------------------------------------------------

/// RULE: a service-linked role's sign-in session duration belongs to the service the role is
/// linked to, so neither way of asking moves it: both the request that names a duration and
/// the request that asks for the reset are refused with the modelled
/// `UnmodifiableEntityException` (HTTP 400, awsQuery code `UnmodifiableEntity`), in the one
/// sentence measured for that setting, and the role keeps what it held.
#[tokio::test]
async fn a_service_linked_roles_signin_session_duration_cannot_be_moved() {
    let router = router();

    // Rows spanning the service the role is linked to.
    for principal in [
        "ecs.amazonaws.com",
        "elasticbeanstalk.amazonaws.com",
        "autoscaling.amazonaws.com",
    ] {
        let (status, created) = call(
            &router,
            "CreateServiceLinkedRole",
            &[("AWSServiceName", principal)],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {principal:?}: CreateServiceLinkedRole must succeed, got {status}: {created}"
        );
        let role_name = element(&created, "RoleName");
        let expected_message = format!(
            "{role_name} is an AWS service linked role, max signin session duration cannot \
             be changed."
        );

        // Both ways of asking: naming a duration, and asking for the reset.
        for (ask, duration, reset) in [
            ("naming a duration", Some(MIN_SIGNIN_SESSION_DURATION), None),
            ("asking for the reset", None, Some(true)),
        ] {
            let (status, body) = Record::Role
                .update(&router, &role_name, duration, reset)
                .await;
            assert_eq!(
                status, 400,
                "case {principal:?}/{ask}: expected the refusal, got {status}: {body}"
            );
            assert_eq!(
                error_code(&body),
                "UnmodifiableEntity",
                "case {principal:?}/{ask}: expected the modelled awsQuery code, got {body}"
            );
            assert_eq!(
                element(&body, "Message"),
                expected_message,
                "case {principal:?}/{ask}: expected the sentence measured for this setting, \
                 got {body}"
            );
            assert_eq!(
                Record::Role.read(&router, &role_name).await,
                None,
                "case {principal:?}/{ask}: a refused request must leave the role holding no \
                 sign-in session duration"
            );
        }
    }
}
