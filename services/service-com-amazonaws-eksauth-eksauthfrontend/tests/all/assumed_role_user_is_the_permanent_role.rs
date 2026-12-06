// SPDX-License-Identifier: CC0-1.0

//! Retired. The rule this suite stated — `assumedRoleUser.arn` carrying the permanent IAM
//! role ARN of the role a pod identity exchange vends a session of — is not what the
//! operation answers: the member is the ASSUMED-ROLE USER of the session that was minted,
//! so it is that session's `sts` identity. The rows that spanned where a role's ARN comes
//! from, the form of that ARN and which role is at the end of a chain now live in
//! [`crate::assumed_role_user_is_the_session_identity`], which asserts that rule over them.
