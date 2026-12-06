// SPDX-License-Identifier: CC0-1.0

//! Which of the triggers a SIGN-IN fires the request's own `ClientMetadata` reaches.
//!
//! `ClientMetadata` is "a map of custom key-value pairs that you can provide as input for any
//! custom workflows that this action triggers", and an operation whose member lists the
//! triggers that input reaches passes it to those and to no other: "the `ClientMetadata` value
//! is passed as input to the functions for only the following triggers: Pre signup, Pre
//! authentication, User migration", while "this request also invokes the functions for the
//! following triggers, but doesn't pass `ClientMetadata`: Post authentication, Custom message,
//! Pre token generation, Create auth challenge, Define auth challenge, Custom email sender,
//! Custom SMS sender" (`InitiateAuth$ClientMetadata` and `AdminInitiateAuth$ClientMetadata` in
//! this service's model, which state the same two lists).
//!
//! So a sign-in does not hand its metadata to a trigger it fires: it hands it to
//! [`SignInMetadata`] once, and every stage of the sign-in asks that for the metadata of the
//! trigger it is about to invoke ([`SignInMetadata::of_trigger`]) — one place where the two
//! lists the member states are written down, rather than a decision taken again at each of the
//! stages a sign-in reaches.

use std::collections::HashMap;

/// Which trigger of a sign-in is about to be handed its event, as the lists in
/// [`SignInMetadata`] name them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trigger {
    /// Pre authentication, which "can evaluate and modify user sign-in events"
    /// (`LambdaConfigType$PreAuthentication`).
    PreAuthentication,
    /// User migration, which resolves a username the pool does not hold
    /// (`LambdaConfigType$UserMigration`).
    UserMigration,
    /// Post authentication, which "can take custom actions after a user signs in"
    /// (`LambdaConfigType$PostAuthentication`).
    PostAuthentication,
    /// Pre token generation, which precedes the tokens a completed sign-in mints.
    PreTokenGeneration,
    /// The define- and create-auth-challenge triggers of the custom authentication
    /// sequence, which a sign-in of that flow reaches together
    /// ([`crate::state::custom_auth::start_custom_auth`]).
    CustomAuthChallenge,
    /// Whichever trigger the pool routes a message this stage DELIVERS to: its custom
    /// message function, or the custom sender of the medium the message travels over
    /// ([`super::message_delivery`]). All three are on the withheld list.
    MessageDelivery,
}

/// The `ClientMetadata` a sign-in request assigned, handed out per trigger.
#[derive(Debug, Clone, Copy, Default)]
pub struct SignInMetadata<'request> {
    /// What the request's own `ClientMetadata` member carried, and `None` for a request that
    /// assigned none.
    assigned: Option<&'request HashMap<String, String>>,
}

impl<'request> SignInMetadata<'request> {
    /// The metadata a sign-in request assigned, as its `ClientMetadata` member carried it.
    #[must_use]
    pub fn of(assigned: Option<&'request HashMap<String, String>>) -> Self {
        Self { assigned }
    }

    /// What `trigger` is handed: the metadata the request assigned for a trigger the sign-in
    /// "is passed as input to", and none at all for one it "invokes … but doesn't pass
    /// `ClientMetadata`" to.
    #[must_use]
    pub fn of_trigger(self, trigger: Trigger) -> Option<&'request HashMap<String, String>> {
        match trigger {
            Trigger::PreAuthentication | Trigger::UserMigration => self.assigned,
            Trigger::PostAuthentication
            | Trigger::PreTokenGeneration
            | Trigger::CustomAuthChallenge
            | Trigger::MessageDelivery => None,
        }
    }
}
