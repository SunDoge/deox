//! The Deox sources shipped with the compiler. Keep them in this package so
//! a standard-library-only change also participates in workspace releases.
include!(concat!(env!("OUT_DIR"), "/stdlib.rs"));
