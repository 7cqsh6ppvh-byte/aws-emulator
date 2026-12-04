// SPDX-License-Identifier: CC0-1.0

//! How this service states a request the framework refused BEFORE any handler ran: a
//! `@required` member the request omitted, and a value the model's own constraints refuse.
//!
//! Both are found while the request is read and walked, so the framework answers them in
//! its own refusal body, whose prose member is spelled `message`. EC2 Instance Connect
//! states such a request as its modelled `InvalidArgsException` ("One of the parameters is
//! not valid.", `@httpError` 400), and the only member that shape declares is spelled
//! `Message` (`smithy_query(query="shape",shape="InvalidArgsException")`). An SDK reads the
//! reason off the member the model declares, so a body that spells it otherwise carries no
//! reason to the caller at all — and this operation's 400-class refusals are several
//! (a malformed key, an unknown instance, an unsupported OS user, a stopped instance), so
//! the reason is what tells them apart.
//!
//! The refusal hook ([`crate::service::EmulatedService::override_refusal`]) can reword such
//! a refusal but not RESHAPE it: it chooses a code and a sentence, and the framework writes
//! them into its own body. So the refusal is made HERE instead, where the modelled shape
//! itself is serialized through the model's own schema — the same path a handler-raised
//! `InvalidArgsException` takes, and therefore the same body.
//!
//! Everything else about the request is left exactly as it was: one that breaks no modelled
//! rule is handed to the generated operation, which runs the whole framework sequence over
//! the same bytes, and a failure that is not a refusal of a value at all — a body the codec
//! cannot read — keeps the framework's own answer, because no modelled rule was broken by
//! it.

use std::collections::HashMap;

use smithy_server_runtime::{ErasedOperation, Operation};

use super::boundary_refusal::BoundaryRefusal;
use crate::ops::send_serial_console_ssh_public_key::{
    SendSerialConsoleSSHPublicKey, SendSerialConsoleSSHPublicKeyErrorModeled,
};
use crate::ops::send_ssh_public_key::{SendSSHPublicKey, SendSSHPublicKeyErrorModeled};
use crate::ops::types::InvalidArgsException;

/// One wrapper per operation, keyed by the name the model names that operation by
/// ([`Operation::NAME`], the same key the generated routing table uses).
///
/// Built once when the service is constructed, never per request.
///
/// BOTH operations are listed, because both model `InvalidArgsException` and both carry
/// members the model constrains (`smithy_query(query="digest")`): the refusal is the
/// service's, not one operation's.
pub(crate) fn modelled_refusal_table<Eng: Send + Sync + 'static>(
) -> HashMap<&'static str, Box<dyn ErasedOperation>> {
    let mut wrappers: HashMap<&'static str, Box<dyn ErasedOperation>> = HashMap::new();
    register(
        &mut wrappers,
        BoundaryRefusal::<SendSSHPublicKey<Eng>>::new(|message| {
            SendSSHPublicKeyErrorModeled::InvalidArgsException(InvalidArgsException {
                message: Some(message),
            })
            .into()
        }),
    );
    register(
        &mut wrappers,
        BoundaryRefusal::<SendSerialConsoleSSHPublicKey<Eng>>::new(|message| {
            SendSerialConsoleSSHPublicKeyErrorModeled::InvalidArgsException(
                InvalidArgsException {
                    message: Some(message),
                },
            )
            .into()
        }),
    );
    wrappers
}

/// Register one operation's wrapper under the key the model names that operation by, read
/// off the operation itself so the table cannot be keyed by a hand-typed name that drifts
/// from the model.
fn register<Op: Operation>(
    wrappers: &mut HashMap<&'static str, Box<dyn ErasedOperation>>,
    wrapper: BoundaryRefusal<Op>,
) {
    wrappers.insert(Op::NAME, Box::new(wrapper));
}
