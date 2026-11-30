//! Bounded, UI-independent data shared by quick preview and the one Inspector.
//! Commands are intents: the existing operation/tag actors must still admit them.
pub mod card;
pub mod markdown;
pub mod selection;

pub use card::*;
pub use selection::*;

pub mod pdf;
pub mod pdf_reader;
pub mod pdf_text;
