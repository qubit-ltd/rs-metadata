// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Fuzz-target access to the shared bounded-encoding oracle.

#[path = "../../tests/support/bounded_encode.rs"]
mod shared;

pub use shared::caps;
pub use shared::check;
pub use shared::check_validation;
pub use shared::check_with_payload_limit;

const _: fn(&qubit_metadata::Metadata, usize, u8) = check_validation;
