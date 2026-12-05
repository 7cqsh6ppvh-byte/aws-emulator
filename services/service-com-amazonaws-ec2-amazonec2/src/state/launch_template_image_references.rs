// SPDX-License-Identifier: CC0-1.0

//! The FORM an `ImageId` a LAUNCH TEMPLATE WRITE stores has to be printed in.
//!
//! "The ID of the AMI. Alternatively, you can specify a Systems Manager parameter, using one
//! of the following formats. The Systems Manager parameter will resolve to an AMI ID on
//! launch" (`RequestLaunchTemplateData$ImageId`): the member carries EITHER an AMI id or a
//! reference to a parameter that holds one, so a value that is neither names no image any
//! launch from the template could ever run, and the write is refused rather than stored.
//!
//! The refusal is EC2's own for a value it cannot read as an AMI id — HTTP 400
//! `InvalidAMIID.Malformed` — in the sentence a launch-template write was recorded answering
//! it with, which states the two forms an AMI id is printed in
//! ([`invalid_launch_template_image_id`]). The screen is of the printed FORM only: whether an
//! AMI of that id EXISTS is resolved at launch, where "the Systems Manager parameter will
//! resolve to an AMI ID on launch" puts every other reading of this member, so a template may
//! name an image of another account the way AWS lets one.
//!
//! Both writers read it — `CreateLaunchTemplate` and `CreateLaunchTemplateVersion` — so the
//! two cannot judge one launch parameter differently, the same way the findings they report
//! and the `resolve:ssm:` reference they resolve are read once
//! ([`super::launch_template_warnings`], [`super::ssm_image_aliases`]).

use crate::scaffolded::Scaffolded;

use super::{
    echoed_resource_id, image_id_is_well_formed, ssm_image_alias_parameter,
    INVALID_AMI_ID_MALFORMED,
};

/// Refuse an `ImageId` a launch-template write cannot read as an AMI id: HTTP 400
/// `InvalidAMIID.Malformed`, `The image ID '<the value sent>' is not valid. The expected
/// format is ami-xxxxxxxx or ami-xxxxxxxxxxxxxxxxx.`
///
/// The fixed text is the recorded sentence of this refusal, which names the two printed forms
/// of an AMI id; the one variable part is the value the REQUEST sent, bounded the way every
/// echoed id of this crate is ([`echoed_resource_id`]). Kept beside the other
/// `InvalidAMIID.Malformed` wordings this crate answers
/// ([`super::invalid_ami_id_malformed`] for the readers of one stored image,
/// [`super::invalid_ami_id_malformed_expecting_ami`] for the launch path) rather than
/// replacing one of them, because which sentence a validator answers is a fact of that
/// validator's own recorded refusal.
pub fn invalid_launch_template_image_id<E>(image_id: &str) -> Scaffolded<E> {
    Scaffolded::service_error(
        INVALID_AMI_ID_MALFORMED,
        400,
        format!(
            "The image ID '{}' is not valid. The expected format is ami-xxxxxxxx or \
             ami-xxxxxxxxxxxxxxxxx.",
            echoed_resource_id(image_id)
        ),
    )
}

/// Screen the `ImageId` the launch parameters of a launch-template write carry.
///
/// A value carrying TEXT has to be printed either as an AMI id
/// ([`image_id_is_well_formed`], the two published forms the refusal's sentence names) or as a
/// Systems Manager parameter reference ([`ssm_image_alias_parameter`], whose forms the service
/// that OWNS parameters reads); anything else is refused
/// ([`invalid_launch_template_image_id`]) and nothing is stored.
///
/// A value with NO text, and an absent member, name no image at all: that is a set of launch
/// parameters which says nothing about an image rather than one naming an image that cannot
/// exist, which is the reading every other resolution of these parameters takes of a field
/// carrying no text ([`super::launch_template_parameters`]).
pub fn screen_launch_template_image_id<E>(image_id: Option<&str>) -> Result<(), Scaffolded<E>> {
    let Some(image_id) = image_id.filter(|value| !value.is_empty()) else {
        return Ok(());
    };
    if ssm_image_alias_parameter(image_id).is_some() || image_id_is_well_formed(image_id) {
        return Ok(());
    }
    Err(invalid_launch_template_image_id(image_id))
}
