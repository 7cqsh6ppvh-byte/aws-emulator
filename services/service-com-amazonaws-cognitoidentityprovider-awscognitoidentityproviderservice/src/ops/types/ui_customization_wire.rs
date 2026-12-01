// SPDX-License-Identifier: CC0-1.0

//! The `UICustomizationType` object the classic hosted UI operations answer
//! with, as AWS carries it on the wire.
//!
//! Every answer that renders a hosted UI customization holding a style sheet
//! publishes WHERE that style sheet is served (`CSSUrl`), beside the
//! `CSSVersion` it is published under: a browser rendering the hosted UI fetches
//! the document from that locator, so an answer without it looks like a
//! customization that was never applied. The published model snapshot in this
//! directory's `smithy-model/` declares the shape without that member, so it is
//! declared HERE rather than beside the other shapes several operations reach —
//! generated, like every modelled shape in this crate, from the small overlay
//! model `smithy-model/local-additions.json`, which restates
//! `UICustomizationType` with the member AWS answers with and with every other
//! member against the snapshot's own targets, so each length and pattern
//! constraint is captured exactly as the snapshot spells it (see
//! `smithy-model/LOCAL-ADDITIONS.md`). Nothing about the wire is hand-written:
//! the member names, the shape ids and the constraints all come from that file.
//!
//! What the member CARRIES is not decided here: it is the locator of the
//! document the level has STORED ([`crate::state::hosted_css_url`], served back
//! by `crate::service`), so an answer publishes a URL this emulator itself
//! serves those bytes on, and a level holding no style sheet publishes none.
#![allow(unused_imports)]

use super::*;

smithy_macros::smithy_model!("smithy-model/local-additions.json");

/// A container for the UI customization information for the hosted UI in a user
/// pool, as the two hosted UI customization operations answer it.
#[smithy_macros::smithy(shape = "com.amazonaws.cognitoidentityprovider#UICustomizationType")]
#[derive(Debug, Clone, Default)]
pub struct UICustomizationType {
    pub user_pool_id: Option<String>,
    pub client_id: Option<String>,
    pub image_url: Option<String>,
    pub css: Option<String>,
    pub css_url: Option<String>,
    pub css_version: Option<String>,
    pub last_modified_date: Option<::aws_smithy_types::DateTime>,
    pub creation_date: Option<::aws_smithy_types::DateTime>,
}
