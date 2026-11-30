// SPDX-License-Identifier: CC0-1.0

//! The stages an image build passes through before it ends, and the state a read of the image
//! reports while it is in one of them.
//!
//! A build is not one step: "a new image moves through build, test, and distribution statuses
//! during creation, and ends in the `AVAILABLE`, `FAILED`, or `CANCELLED` state" (the modelled
//! `ImageState`'s `status`, whose target enum declares those stages as
//! `PENDING, CREATING, BUILDING, TESTING, DISTRIBUTING, INTEGRATING` before the three end
//! states — `smithy_query(query="shape",shape="ImageStatus")`). So a build this emulator
//! queues reports the stage it is at, one stage at a time, and reaches an end state only after
//! the last of them:
//!
//! * it is QUEUED when the call that started it answers — `StartImagePipelineExecution`
//!   "returns as soon as Image Builder creates the new image resource and queues the build",
//!   which is what [`super::IMAGE_STATUS_PENDING`] says;
//! * it then BUILDS the image on a build instance, TESTS the image it built, and DISTRIBUTES
//!   the result — the three stages that sentence names, each a stage of the image creation
//!   process in its own right ([`super::IMAGE_PHASE_BUILDING`],
//!   [`super::IMAGE_PHASE_TESTING`], [`super::IMAGE_PHASE_DISTRIBUTING`]);
//! * the TEST stage is one a build may not run at all: `imageTestsEnabled` "specifies whether
//!   tests run after building the image"
//!   (`smithy_query(query="doc",shape="ImageTestsConfiguration",member="imageTestsEnabled")`),
//!   so a build whose tests are switched off moves from building straight to distributing.
//!
//! Each stage takes one span ([`super::IMAGE_BUILD_SPAN`]) and the stages run in turn, since
//! each one works on what the stage before it produced — a build cannot test an image it has
//! not built or distribute one it has not tested. The stage a build is at is therefore read
//! from the CLOCK against the instant the build started ([`ImageBuildVersionRecord::started_at`])
//! and nothing has to poll or materialise it; the instant the whole build is due is the one its
//! last stage ends on ([`image_build_due_at`]).
//!
//! What the build ENDS in is the other half of the same sentence. A build whose work could not
//! be done ends `FAILED` rather than available, and this store holds WHY on the build version
//! ([`ImageBuildVersionRecord::failure_reason`]): the modelled `ImageState`'s `reason` is "the
//! reason for the status of the image" and its `failureContext` carries "the details about the
//! failure, for images that failed to complete. Image Builder only sets this property when the
//! image status is `FAILED`" — so both are reported for a build that failed and for no other
//! ([`ImageBuildVersionRecord::state_at`]).

use std::time::{Duration, SystemTime};

use crate::ops::types::{ImageFailureContext, ImageState, ImageTestsConfiguration};

use super::{
    ComAmazonawsImagebuilderImagebuilderState, ImageBuildVersionRecord, DEFAULT_IMAGE_TESTS_ENABLED,
    IMAGE_BUILD_SPAN, IMAGE_PHASE_BUILDING, IMAGE_PHASE_DISTRIBUTING, IMAGE_PHASE_TESTING,
    IMAGE_STATUS_AVAILABLE, IMAGE_STATUS_FAILED, IMAGE_STATUS_PENDING,
};

/// The stages a build that runs its tests passes through, in the order it runs them: queued,
/// then the build, test and distribution stages the modelled `ImageState` names.
pub const IMAGE_BUILD_PHASES: &[&str] = &[
    IMAGE_STATUS_PENDING,
    IMAGE_PHASE_BUILDING,
    IMAGE_PHASE_TESTING,
    IMAGE_PHASE_DISTRIBUTING,
];

/// The stages a build whose tests are switched off passes through: the same stages without the
/// test stage, which `imageTestsEnabled` says does not run.
pub const IMAGE_BUILD_PHASES_WITHOUT_TESTS: &[&str] = &[
    IMAGE_STATUS_PENDING,
    IMAGE_PHASE_BUILDING,
    IMAGE_PHASE_DISTRIBUTING,
];

/// The stages a build configured with `tests` passes through.
///
/// A configuration that carries no `imageTestsEnabled` runs its tests, which is that member's
/// own documented default ([`DEFAULT_IMAGE_TESTS_ENABLED`]).
#[must_use]
pub fn image_build_phases(tests: &ImageTestsConfiguration) -> &'static [&'static str] {
    if tests
        .image_tests_enabled
        .unwrap_or(DEFAULT_IMAGE_TESTS_ENABLED)
    {
        IMAGE_BUILD_PHASES
    } else {
        IMAGE_BUILD_PHASES_WITHOUT_TESTS
    }
}

/// How long a build configured with `tests` runs for: one span per stage it passes through.
#[must_use]
pub fn image_build_duration(tests: &ImageTestsConfiguration) -> Duration {
    IMAGE_BUILD_SPAN * u32::try_from(image_build_phases(tests).len()).unwrap_or(1)
}

/// The instant a build queued at `queued_at` and configured with `tests` is due to end, which
/// is the instant its last stage ends on.
#[must_use]
pub fn image_build_due_at(
    queued_at: SystemTime,
    tests: &ImageTestsConfiguration,
) -> Option<SystemTime> {
    queued_at.checked_add(image_build_duration(tests))
}

impl ImageBuildVersionRecord {
    /// The stages the build of this build version passes through
    /// ([`image_build_phases`]), from the test settings it ran under.
    #[must_use]
    pub fn build_phases(&self) -> &'static [&'static str] {
        image_build_phases(&self.image_tests_configuration)
    }

    /// The stage the build of this build version is at the instant `at`, for a build that is
    /// still running.
    ///
    /// One span per stage from the instant the build started, so the stage is read from the
    /// clock and nothing writes it; a build whose start instant this store does not hold
    /// reports the status a queued build reports, there being no elapsed time to place it in a
    /// stage. A build still running past its last stage's span — one whose end the clock has
    /// not reached because something extended it, as a pending cancellation does — is still at
    /// its last stage rather than at none.
    #[must_use]
    pub fn phase_at(&self, at: SystemTime) -> &'static str {
        let phases = self.build_phases();
        let last = phases.len().saturating_sub(1);
        let Some(started) = self.started_at else {
            return IMAGE_STATUS_PENDING;
        };
        let elapsed = at.duration_since(started).unwrap_or_default();
        let spans = usize::try_from(elapsed.as_nanos() / IMAGE_BUILD_SPAN.as_nanos()).unwrap_or(last);
        phases.get(spans.min(last)).copied().unwrap_or(IMAGE_STATUS_PENDING)
    }

    /// The status the build of this build version ENDS in once its stages are behind it: the
    /// failure its run ran into ([`Self::failure_reason`]), and the available status of a build
    /// that produced its image.
    #[must_use]
    pub fn ended_status(&self) -> &'static str {
        if self.failure_reason.is_some() {
            IMAGE_STATUS_FAILED
        } else {
            IMAGE_STATUS_AVAILABLE
        }
    }

    /// "The state of the image" this build version reports at the instant `at`.
    ///
    /// The status the clock decides ([`Self::status_at`]), and — for a build that FAILED, which
    /// is the only status the model reports a failure for — the reason it failed and the
    /// details of that failure: the stage of the image creation process it was at when it
    /// failed ([`Self::stopped_in_phase_at`]). One reading, so a read of the image and a listed
    /// entry of it cannot disagree about the state it is in.
    #[must_use]
    pub fn state_at(&self, at: SystemTime) -> ImageState {
        let status = self.status_at(at);
        let failed = status == IMAGE_STATUS_FAILED;
        ImageState {
            status: Some(status.to_string()),
            reason: failed.then(|| self.failure_reason.clone()).flatten(),
            failure_context: failed.then(|| ImageFailureContext {
                image_status: self.stopped_in_phase_at(at).map(ToString::to_string),
                // Every other member names a workflow step, a component or a distribution
                // that failed; what failed here is the stage itself, so nothing is claimed
                // about a step of it.
                ..ImageFailureContext::default()
            }),
        }
    }
}

impl ComAmazonawsImagebuilderImagebuilderState {
    /// End the build of the build version `arn` in FAILURE, `reason` saying why, and answer
    /// whether this store holds that build version in `request_region`.
    ///
    /// The build fails in the stage whose work could not be done, so the build version ends on
    /// the instant THAT stage was due to end on rather than running the stages behind it: a
    /// build that cannot build its image tests and distributes nothing. Every stage before it
    /// still ran, so the image keeps reporting them until that instant
    /// ([`ImageBuildVersionRecord::phase_at`]) and reports [`IMAGE_STATUS_FAILED`] from it on.
    ///
    /// The stage is also the one the failure is reported in
    /// ([`ImageBuildVersionRecord::stopped_in_phase`]), which is what decides whether a retry
    /// can resume this build: a build that failed in its build stage has no completed stage to
    /// continue after ([`super::RESUMABLE_IMAGE_PHASES`]).
    pub fn fail_image_build(
        &mut self,
        arn: &str,
        request_region: &str,
        phase: &str,
        reason: String,
    ) -> bool {
        let Some(record) = self
            .images
            .get_mut(arn)
            .filter(|record| record.region == request_region)
        else {
            return false;
        };
        let phases = record.build_phases();
        let stages = phases
            .iter()
            .position(|stage| *stage == phase)
            .map_or(phases.len(), |index| index + 1);
        let due = record
            .started_at
            .and_then(|started| {
                started.checked_add(IMAGE_BUILD_SPAN * u32::try_from(stages).unwrap_or(1))
            })
            .or(record.available_at);
        record.failure_reason = Some(reason);
        record.stopped_in_phase = Some(phase.to_string());
        record.available_at = due;
        true
    }
}

#[cfg(test)]
mod tests {
    //! The stage a running build reports and the state a failed one reports, asserted against
    //! the store's own clock so no wall clock can flake them. The wire behaviour — that a
    //! build of a pipeline is observably in flight and that one whose infrastructure cannot be
    //! realised ends FAILED — is asserted through the router in
    //! `tests/all/image_build_lifecycle.rs`.

    use super::*;

    /// The instant a case's build was queued at.
    fn queued() -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(1_000)
    }

    /// A build version queued at [`queued`], running its tests or not.
    fn queued_build(tests_enabled: Option<bool>) -> ImageBuildVersionRecord {
        let tests = ImageTestsConfiguration {
            image_tests_enabled: tests_enabled,
            timeout_minutes: None,
        };
        ImageBuildVersionRecord {
            started_at: Some(queued()),
            available_at: image_build_due_at(queued(), &tests),
            image_tests_configuration: tests,
            ..ImageBuildVersionRecord::default()
        }
    }

    /// RULE: a queued build reports each stage of the image creation process in turn, one span
    /// each, and reaches its end state only after the last of them — the test stage among them
    /// only when the build runs its tests.
    #[test]
    fn a_running_build_reports_the_stage_it_is_at() {
        // (case, whether the build runs its tests, the status it reports each span in)
        let rows: &[(&str, Option<bool>, &[&str])] = &[
            (
                "a build that runs its tests",
                None,
                &[
                    IMAGE_STATUS_PENDING,
                    IMAGE_PHASE_BUILDING,
                    IMAGE_PHASE_TESTING,
                    IMAGE_PHASE_DISTRIBUTING,
                    IMAGE_STATUS_AVAILABLE,
                    IMAGE_STATUS_AVAILABLE,
                ],
            ),
            (
                "a build that runs its tests because its settings say so",
                Some(true),
                &[
                    IMAGE_STATUS_PENDING,
                    IMAGE_PHASE_BUILDING,
                    IMAGE_PHASE_TESTING,
                    IMAGE_PHASE_DISTRIBUTING,
                    IMAGE_STATUS_AVAILABLE,
                ],
            ),
            (
                "a build whose tests are switched off",
                Some(false),
                &[
                    IMAGE_STATUS_PENDING,
                    IMAGE_PHASE_BUILDING,
                    IMAGE_PHASE_DISTRIBUTING,
                    IMAGE_STATUS_AVAILABLE,
                    IMAGE_STATUS_AVAILABLE,
                ],
            ),
        ];
        for (case, tests_enabled, expected) in rows {
            let record = queued_build(*tests_enabled);
            for (span, status) in expected.iter().enumerate() {
                // Half a span in, so each read lands inside the stage it asks about rather
                // than on the boundary between two.
                let at = queued()
                    + IMAGE_BUILD_SPAN * u32::try_from(span).unwrap_or_default()
                    + IMAGE_BUILD_SPAN / 2;
                let actual = record.status_at(at);
                assert_eq!(
                    actual, *status,
                    "case {case:?}: expected {status:?} in span {span}, got {actual:?}"
                );
            }
        }
    }

    /// RULE: a build whose work could not be done ends FAILED on the instant the stage it
    /// failed in was due to end on, reporting the reason it failed and that stage as the stage
    /// the failure occurred in — and a build nothing failed ends available, reporting neither.
    #[test]
    fn a_failed_build_reports_its_reason_and_the_stage_it_failed_in() {
        let mut store = ComAmazonawsImagebuilderImagebuilderState::default();
        let mut record = queued_build(None);
        record.arn = "arn:aws:imagebuilder:us-west-2:000000000000:image/my-image/1.0.0/1"
            .to_string();
        record.region = "us-west-2".to_string();
        let arn = record.arn.clone();
        store.insert_image(record);

        let succeeded = store.image(&arn, "us-west-2").expect("the build version");
        let settled = succeeded.state_at(queued() + image_build_duration(&ImageTestsConfiguration::default()));
        assert_eq!(
            settled.status.as_deref(),
            Some(IMAGE_STATUS_AVAILABLE),
            "case \"a build nothing failed\": got {settled:?}"
        );
        assert!(
            settled.reason.is_none() && settled.failure_context.is_none(),
            "case \"a build nothing failed\": expected no failure reported, got {settled:?}"
        );

        let reason = "The security group 'sg-0123456789abcdef0' does not exist".to_string();
        assert!(
            store.fail_image_build(&arn, "us-west-2", IMAGE_PHASE_BUILDING, reason.clone()),
            "case \"the failure of a stored build\": expected the build version to be found"
        );
        let failed = store.image(&arn, "us-west-2").expect("the build version");
        // The build stage is the second stage, so the build is still running through the
        // first one and ends two spans in.
        let running = failed.status_at(queued() + IMAGE_BUILD_SPAN / 2);
        assert_eq!(
            running, IMAGE_STATUS_PENDING,
            "case \"a failing build before its stage ended\": got {running:?}"
        );
        let state = failed.state_at(queued() + IMAGE_BUILD_SPAN * 2);
        assert_eq!(
            state.status.as_deref(),
            Some(IMAGE_STATUS_FAILED),
            "case \"a failing build once its stage ended\": got {state:?}"
        );
        assert_eq!(
            state.reason.as_deref(),
            Some(reason.as_str()),
            "case \"the reason a failed build reports\": got {state:?}"
        );
        assert_eq!(
            state
                .failure_context
                .as_ref()
                .and_then(|context| context.image_status.as_deref()),
            Some(IMAGE_PHASE_BUILDING),
            "case \"the stage a failed build reports\": got {state:?}"
        );
    }
}
