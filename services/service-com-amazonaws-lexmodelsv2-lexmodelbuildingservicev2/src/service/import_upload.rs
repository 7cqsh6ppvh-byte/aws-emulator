// SPDX-License-Identifier: CC0-1.0

//! Intentionally empty, and not declared as a module anywhere.
//!
//! This file held a route that took the zip archive of an import on a path of this control
//! plane's own, behind a URL `CreateUploadUrl` signed for the `lex` signing name. That is
//! not what the operation publishes: `uploadUrl` is "a pre-signed S3 write URL", an address
//! of the OBJECT STORE, which a caller follows with a plain `PUT` of the archive and
//! nothing else. So the address this service signs now names the archive object's own path
//! in the Amazon S3 this emulator serves (`crate::state::import_upload_url`), that store
//! serves the write, and `StartImport` reads the object back
//! (`crate::state::uploaded_import_archive`) — leaving this route with no address that
//! reaches it.
//!
//! The file is left in place because the issue-fixer tooling can write a file but cannot
//! remove one; nothing compiles it (no module declares it), and it may be deleted outright
//! by anyone touching this crate. Same note as `services/common/src/sigv4_scope.rs`.
