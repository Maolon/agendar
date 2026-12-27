#![deny(unsafe_code)]

mod facade;
#[allow(unsafe_code)]
mod scaffolding;

use scaffolding::UniFfiTag;

pub use facade::*;
