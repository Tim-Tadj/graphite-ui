//! B-rep bodies from Open CASCADE for the `graphite-ui-3d` viewport, through
//! its generic interfaces only: a [`Body`] read from STEP or BREP streams
//! into a layer as a [`BodySource`] whose levels halve the chord tolerance,
//! answers sections with the kernel's exact loops, and maps picks back to
//! the [`TopoId`] of a face, edge or vertex.
//!
//! This crate is `MIT OR Apache-2.0`; Open CASCADE, which it links
//! dynamically, is LGPL-2.1 with an exception, and an application that ships
//! it ships its DLLs under those terms.
mod body;
mod ffi;
mod source;

pub use body::{Body, BodyMesh, Change, OcctError, Operand, Origin, Outline, TopoId, TopoKind};
pub use source::{BodySource, Levels, Part};
