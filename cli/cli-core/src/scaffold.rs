// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The scaffold's shared surface (D.6, WI-1080): the ONE copy of the
//! runtime detection ([`detect`]) and the pure manifest rendering
//! ([`render`]) behind `apprafter app scaffold`, the CLI's `app add`
//! step-0 wizard and the core's Add-wizard local scaffold. Everything
//! here is filesystem reads or pure substitution — no IO writes, no
//! subprocess, no ambient cwd: callers hand an explicit directory and
//! write under their own consent rules.

pub mod detect;
pub mod render;

/// The `.gitignore` entry a scaffold appends so the apprafter CLI's
/// local state folder never lands in the operator's repo. The ONE
/// copy of the effects contract: the CLI's `app scaffold` and the
/// core's Add-wizard local scaffold append this exact line.
pub const GITIGNORE_LOCAL_LINE: &str = ".apprafter/local/";

pub use detect::{detect_runtimes, Confidence, Detection, Runtime};
pub use render::{
    defaults_for, derive_image_from_url, derive_image_ref, kebab_to_camel, needs_block,
    parse_runtime_slug, render_application, render_template, ImageRef, RuntimeDefaults,
    DEFAULT_NAMESPACE, KNOWN_NEEDS,
};
