// SPDX-License-Identifier: CC0-1.0

//! Which stored image build version a reference to an image reaches, and what a read of
//! that build version reports.
//!
//! An image is the one resource of this service a reference may reach in TWO ways, and
//! `GetImage`'s `imageBuildVersionArn` states both: "You can specify a full build version
//! ARN, or a version ARN with or without wildcards (x.x.x, 1.x.x, or 1.0.x). A version or
//! wildcard ARN resolves to the latest matching build version that has reached AVAILABLE
//! status. … To get an image in any other state, such as a failed or in-progress build,
//! specify the full build version ARN." So:
//!
//! * a BUILD version ARN names one build and reaches it whatever status it reports — which
//!   is what lets a caller watch the build it just queued;
//! * a VERSION ARN, wildcards admitted in trailing nodes as every versioned reference of
//!   this service admits them ([`super::VersionedReference`]), reaches the greatest matching
//!   version's greatest build among the builds that have reached
//!   [`super::IMAGE_STATUS_AVAILABLE`] — a status the CLOCK decides
//!   ([`ImageBuildVersionRecord::status_at`]), so an outstanding build is reached by its own
//!   build version ARN and by no version ARN until it is due.
//!
//! What a read reports is what the build RECORDED ([`ImageBuildVersionRecord`]), plus the
//! resources that record references, each read back from the store it is held in
//! ([`ComAmazonawsImagebuilderImagebuilderState::image_view`]) — so a recipe or a
//! configuration a read reports is one this service still holds, and one that has since been
//! deleted is reported by neither.

use std::time::SystemTime;

use crate::ops::types::Image;

use super::{
    managed_image_view, normalized_name, parse_semantic_version, reported_tags, version_admits,
    ComAmazonawsImagebuilderImagebuilderState, ContainerRecipeRecord,
    DistributionConfigurationRecord, ImageBuildVersionRecord, ImageRecipeRecord,
    InfrastructureConfigurationRecord, ARN_SERVICE, IMAGE_ARN_PREFIX, IMAGE_STATUS_AVAILABLE,
};

/// The base image a read of `record` reports for the recipe it reports: the ONE image version
/// the build resolved and ran on, when it recorded one, and the recipe's own stored reference
/// otherwise.
///
/// A recipe keeps the reference its create carried, wildcard version nodes included, and a read
/// of the RECIPE reports that — what is stored. A read of an IMAGE reports what the build did:
/// "the image recipe that Image Builder used to create the image", resolved at the instant the
/// build started, so the base image it names is the one image the build built on.
fn built_on(record: &ImageBuildVersionRecord, stored: Option<String>) -> Option<String> {
    record.parent_image.clone().or(stored)
}

/// What `arn` names as a reference to an image resource of `request_region`, when its OWNER
/// field is one `owned_by` admits — and `None` for an ARN that addresses any other endpoint,
/// or that is no image ARN of this service at all.
///
/// The one reading of what an image ARN addresses: an endpoint is regional, so the Region the
/// ARN carries has to be the one the request reached, and whose image it is, is the owner field
/// — which the two callers admit differently, since this store holds the builds of ONE account
/// while the published catalog is a second owner the same endpoint serves reads of.
fn addressed_image_reference(
    arn: &str,
    request_region: &str,
    owned_by: impl Fn(&str) -> bool,
) -> Option<super::VersionedReference> {
    let parsed = ::service_common::arn::parse_of(arn, ARN_SERVICE)?;
    if !owned_by(parsed.account) {
        return None;
    }
    let reference = super::VersionedReference::parse(arn, IMAGE_ARN_PREFIX)?;
    (reference.region == request_region).then_some(reference)
}

/// Whether `arn` ADDRESSES an image resource of the endpoint a request for `request_region`
/// reached: one in that Region, owned either by the account this emulator serves or by the
/// published catalog this same endpoint answers reads of ([`super::managed_image`]).
///
/// Addressing is a question about the ARN alone and not about what this store holds: an
/// endpoint is regional and serves one account's resources beside that catalog, so an image ARN
/// whose own Region or account fields name another endpoint names a resource no call to this one
/// can reach, whether or not anything was ever created under it. An operation that reports a
/// resource MISSING for a value it cannot reach asks this, so the report follows the ARN the
/// caller sent rather than the contents of what it addressed.
#[must_use]
pub fn addresses_image_build_version(arn: &str, request_region: &str) -> bool {
    addressed_image_reference(arn, request_region, |account| {
        // An account id in the owner field names an image an ACCOUNT built, and this endpoint
        // serves one account; any other owner form is the published catalog's, read by its own
        // rule ([`super::managed_image`], which admits exactly the non-account owners).
        account == ::engine::EMULATOR_ACCOUNT_ID || !::service_common::arn::is_account_id(account)
    })
    .is_some()
}

impl ImageBuildVersionRecord {
    /// The semantic version this build version reports: its three assigned nodes and the
    /// build number Image Builder assigned as the fourth.
    ///
    /// "The semantic version has four nodes: `<major>.<minor>.<patch>/<build>`. You can
    /// assign values for the first three … Image Builder automatically assigns the build
    /// number to the fourth node" (the modelled `version` member of `Image`), whose target
    /// shape is the one that admits that fourth node (`VersionNumberWithBuild`), unlike the
    /// version-level resource's (`ImageVersion`'s `version`, `VersionNumber`).
    #[must_use]
    pub fn semantic_version(&self) -> String {
        format!("{}/{}", self.version, self.build_version)
    }
}

impl ComAmazonawsImagebuilderImagebuilderState {
    /// The image the ARN `reference` reaches at the instant `at`, as the modelled `Image` a
    /// read of it reports, or `None` when it reaches none.
    ///
    /// An image ARN carries the account that OWNS the image, and the two owners a read's
    /// modelled ARN admits are read by their own rules: an ARN of THIS account reaches a build
    /// version this store holds ([`Self::resolve_image`]), and one of Amazon's published
    /// catalog reaches an image of that catalog ([`super::managed_image_view`]), which no
    /// build of this account ever files.
    #[must_use]
    pub fn image_answer(
        &self,
        reference: &str,
        request_region: &str,
        at: SystemTime,
    ) -> Option<Image> {
        if let Some(published) = managed_image_view(reference, request_region) {
            return Some(published);
        }
        self.resolve_image(reference, request_region, at)
            .map(|record| self.image_view(record, at))
    }

    /// The image build version the ARN `reference` reaches at the instant `at`, when one is
    /// stored in `request_region`.
    ///
    /// The two readings of a reference the module docs state: an exact build version ARN
    /// reaches that build in any status, and a version ARN the latest matching build that
    /// has reached [`super::IMAGE_STATUS_AVAILABLE`]. `None` when `reference` is not an image
    /// ARN of this service, names another Region, or reaches nothing stored.
    #[must_use]
    pub fn resolve_image(
        &self,
        reference: &str,
        request_region: &str,
        at: SystemTime,
    ) -> Option<&ImageBuildVersionRecord> {
        // An image ARN carries the account that owns the image and this store holds the
        // resources of ONE account, so an ARN naming another owner reaches nothing here —
        // Amazon's published catalog included, which is read by its own rule
        // ([`super::managed_image_view`]) — and a regional endpoint serves only its own
        // Region's resources, so a build version of another Region is reached by no reference
        // of this one ([`addressed_image_reference`], the one reading of both).
        let reference = addressed_image_reference(reference, request_region, |account| {
            account == ::engine::EMULATOR_ACCOUNT_ID
        })?;
        let named = |record: &&ImageBuildVersionRecord| {
            record.region == request_region
                && reference.name == normalized_name(&record.name)
                && version_admits(&reference.version, &record.version)
        };
        match reference.build_version {
            Some(build_version) => self
                .images
                .values()
                .find(|record| named(record) && record.build_version == build_version),
            None => self
                .images
                .values()
                .filter(|record| {
                    named(record) && record.status_at(at) == IMAGE_STATUS_AVAILABLE
                })
                .max_by_key(|record| {
                    (
                        parse_semantic_version(&record.version).unwrap_or_default(),
                        record.build_version,
                    )
                }),
        }
    }

    /// The build version `record` holds as the modelled `Image` a read reports at the
    /// instant `at`.
    ///
    /// Every member is either what the build recorded or a resource that build referenced,
    /// read back from this store under the Region the build ran in — so what a read reports
    /// about the recipe or the configurations of an image cannot drift from what this service
    /// holds for them, and a reference whose resource has since been deleted reports none.
    #[must_use]
    pub fn image_view(&self, record: &ImageBuildVersionRecord, at: SystemTime) -> Image {
        Image {
            arn: Some(record.arn.clone()),
            r#type: record.image_type.clone(),
            name: Some(record.name.clone()),
            version: Some(record.semantic_version()),
            platform: record.platform.clone(),
            enhanced_image_metadata_enabled: Some(record.enhanced_image_metadata_enabled),
            // "The operating system version for instances that launch from this image": the
            // operating system of the base image the build ran against, as the build recorded
            // it — the same answer a listed summary gives
            // ([`ImageBuildVersionRecord::summary`]).
            os_version: record.os_version.clone(),
            // "The state of the image", read the one way this record reports it
            // ([`ImageBuildVersionRecord::state_at`]): the status the clock decides against
            // the stages the build passes through, and the reason and failure details of a
            // build that failed.
            state: Some(record.state_at(at)),
            // "For images that distribute an AMI, this is the image recipe that Image Builder
            // used to create the image. For container images, this is empty" — and the other
            // way around for `containerRecipe`. Which of the two a build recorded is the kind
            // of recipe it was built from. The recipe a read of an IMAGE reports carries the
            // base image that build RESOLVED rather than the reference the recipe was created
            // with ([`built_on`]): a recipe may name a whole version line, and what the build
            // ran on was one image version of it.
            image_recipe: record
                .image_recipe_arn
                .as_deref()
                .and_then(|arn| self.image_recipe(arn, &record.region))
                .map(ImageRecipeRecord::view)
                .map(|mut view| {
                    view.parent_image = built_on(record, view.parent_image);
                    view
                }),
            container_recipe: record
                .container_recipe_arn
                .as_deref()
                .and_then(|arn| self.container_recipe(arn, &record.region))
                .map(ContainerRecipeRecord::view)
                .map(|mut view| {
                    view.parent_image = built_on(record, view.parent_image);
                    view
                }),
            // "The name of the image pipeline that created this image. Image Builder doesn't
            // return this field for new images. Use sourcePipelineArn instead."
            source_pipeline_name: None,
            source_pipeline_arn: record.source_pipeline_arn.clone(),
            infrastructure_configuration: record
                .infrastructure_configuration_arn
                .as_deref()
                .and_then(|arn| self.infrastructure_configuration(arn, &record.region))
                .map(InfrastructureConfigurationRecord::view),
            distribution_configuration: record
                .distribution_configuration_arn
                .as_deref()
                .and_then(|arn| self.distribution_configuration(arn, &record.region))
                .map(DistributionConfigurationRecord::view),
            image_tests_configuration: Some(record.image_tests_configuration.clone()),
            date_created: Some(record.date_created.clone()),
            // "The output resources that Image Builder produces for this image": the AMIs
            // the build registered with Amazon EC2, reported from the instant the build is
            // due on ([`ImageBuildVersionRecord::output_resources`]).
            output_resources: record.output_resources(at),
            tags: Some(reported_tags(record.tags.as_ref())),
            build_type: record.build_type.clone(),
            // "The origin of the base image that Image Builder used to build this image": a
            // recipe's `parentImage` is caller-supplied text that nothing here can place in
            // that enum, so none is reported.
            image_source: None,
            // "Contains information about the current state of scans for this image": no scan
            // of an image runs in this emulator, so there is no scan whose state to report —
            // unlike the scanning SETTINGS below, which are what the build was configured
            // with.
            scan_state: None,
            image_scanning_configuration: record.image_scanning_configuration.clone(),
            // "The time when deprecation occurs for an image resource" and "identifies the
            // last runtime instance of the lifecycle policy to take action on the image":
            // nothing has deprecated this image and no lifecycle execution has acted on it.
            deprecation_time: None,
            lifecycle_execution_id: None,
            execution_role: record.execution_role.clone(),
            execution_id: record.execution_id.clone(),
            workflows: record.workflows.clone(),
            logging_configuration: record.logging_configuration.clone(),
        }
    }

    /// Ask for the build of the build version `arn` to be stopped at the instant `at`, and
    /// answer whether this store holds that build version in `request_region`.
    ///
    /// "Cancellation is asynchronous: the request returns immediately, then Image Builder stops
    /// the running build and moves the image to the CANCELLED state. Output resources that the
    /// build already created, such as AMIs and snapshots, aren't removed"
    /// (`CancelImageCreation`) — so the build is the running one until its cancellation is
    /// due ([`super::IMAGE_CANCELLATION_SPAN`]) and reports
    /// [`super::IMAGE_STATUS_CANCELLED`] from that instant on, which the clock decides
    /// ([`ImageBuildVersionRecord::status_at`]); the build it stopped never reaches its
    /// available instant, and what that build already registered stays on the record for a
    /// re-run ([`Self::rerun_image_build`]) to replace.
    ///
    /// The PHASE the build was running is recorded on it as well
    /// ([`ImageBuildVersionRecord::stopped_in_phase`]), since that is the stage of the image
    /// creation process the build stopped at, and what decides whether a retry may resume it
    /// ([`ImageBuildVersionRecord::stopped_in_phase_at`]). It is the stage the build had
    /// reached when the cancellation was asked for ([`ImageBuildVersionRecord::phase_at`]) —
    /// and the build stage for a build whose stages had not begun, whose first stage's work is
    /// then the work the cancellation left undone. The phase the cancellation asked for FIRST
    /// is the one that stands, since that is the cancellation that is due.
    pub fn cancel_image_build(&mut self, arn: &str, request_region: &str, at: SystemTime) -> bool {
        let Some(record) = self
            .images
            .get_mut(arn)
            .filter(|record| record.region == request_region)
        else {
            return false;
        };
        let stopped_in = match record.phase_at(at) {
            super::IMAGE_STATUS_PENDING => super::IMAGE_PHASE_BUILDING,
            stage => stage,
        };
        record
            .stopped_in_phase
            .get_or_insert_with(|| stopped_in.to_string());
        let due = at.checked_add(super::IMAGE_CANCELLATION_SPAN);
        record.cancelled_at = match (record.cancelled_at, due) {
            // A build already being stopped is not made to run longer by a second request to
            // stop it: the cancellation asked for first is the one that is due.
            (Some(asked), Some(due)) => Some(asked.min(due)),
            (asked, due) => asked.or(due),
        };
        true
    }

    /// Re-run the build of the build version `arn` in place at the instant `at`, and answer
    /// whether this store holds that build version in `request_region`.
    ///
    /// "The image re-runs asynchronously in place: the same build version returns to the test
    /// or distribution phase where it failed and continues from there. No new image build
    /// version is created" (`RetryImage`) — so the SAME record is the one that runs, and it
    /// RESUMES: the stage it stopped in is the stage it is at again
    /// ([`ImageBuildVersionRecord::phase_at`]), the stages behind that one are not run again,
    /// and the build is due when the stages still ahead of it have each had their span
    /// ([`super::IMAGE_BUILD_SPAN`]). The status it ended in, the phase its stopped run ended
    /// in, the reason it failed and any cancellation that stopped it are no longer what it
    /// reports, and what the ended run produced is no longer what this build version produced.
    ///
    /// Whether the re-run ends in failure again is decided by the re-run itself, exactly as it
    /// was for the first run ([`super::launch_image_build`]), so a build whose infrastructure
    /// still cannot be realised fails again and one whose infrastructure now exists does not.
    pub fn rerun_image_build(
        &mut self,
        arn: &str,
        request_region: &str,
        at: SystemTime,
    ) -> bool {
        let Some(record) = self
            .images
            .get_mut(arn)
            .filter(|record| record.region == request_region)
        else {
            return false;
        };
        let phases = record.build_phases();
        // The stage the stopped run ended in, which the re-run returns to: a record that
        // stopped in none of them runs every stage again.
        let resumed_at = record
            .stopped_in_phase
            .as_deref()
            .and_then(|stopped| phases.iter().position(|stage| *stage == stopped))
            .unwrap_or_default();
        let ahead = u32::try_from(phases.len() - resumed_at).unwrap_or(1);
        record.terminal_status = None;
        record.cancelled_at = None;
        record.stopped_in_phase = None;
        record.failure_reason = None;
        record.started_at = at.checked_sub(
            super::IMAGE_BUILD_SPAN * u32::try_from(resumed_at).unwrap_or_default(),
        );
        record.available_at = at.checked_add(super::IMAGE_BUILD_SPAN * ahead);
        record.output_amis.clear();
        true
    }
}
