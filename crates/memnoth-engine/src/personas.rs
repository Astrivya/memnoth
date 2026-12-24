//! Synthetic teammate persona cards: a pure, evidence-built model of
//! expertise for a scope — never a person.
//!
//! A card binds a scope to four strictly separate evidence layers
//! (declared, derived, attested, operational), pinning every facet to at
//! least one evidence reference. Layers are never merged: an operational
//! rotation facet is not expertise, and a derived facet is not an
//! attestation.
//!
//! The display name is derived from the scope and the world reference at
//! build time. There is deliberately no caller-supplied name, author-as-
//! subject, approval, assignment, signing, paging, or access-grant field
//! anywhere on the card or its build input: the authority envelope is
//! [`ZeroAuthority`], whose authority flags are fixed to `false` by
//! construction and have no setters. Advisory pre-review and rehearsal
//! use are recorded separately and grant nothing.
//!
//! Cards can also be built from raw facet evidence via
//! [`build_persona_card_from_evidence`]. Evidence that has expired at
//! the build instant is skipped, never re-layered into a weaker layer:
//! an expired attested facet is not downgraded to derived, because a
//! derived facet is not an attestation and layers are never merged.
//! [`build_persona_card_from_evidence_with_report`] additionally
//! surfaces every facet omitted that way as a [`SkippedFacet`].

use std::fmt;
#[cfg(test)]
mod tests;

include!("personas/core.rs");
include!("personas/model.rs");
include!("personas/ops.rs");
include!("personas/view.rs");
