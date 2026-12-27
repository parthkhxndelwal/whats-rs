// Shim for production ui/bubble.rs, like widgets.rs.
use super::format;
use super::widgets;
pub use super::{Element, Message};

#[path = "../../../src/ui/bubble.rs"]
mod prod;

pub use prod::*;
