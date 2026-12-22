//! Where result columns come from and what an agent sees of them.

mod apply;
mod db_error;
mod decide;
mod format;
mod origin;
mod probe;
mod rules;
mod scope;
mod switch;

pub use db_error::error_text;
pub use decide::{Masking, Treatment, decide};
pub use format::hide_emails;
pub use origin::{Analysis, ColumnRef, Origin, analyse};
pub use probe::Probes;
pub use rules::{Exception, Kind, Pattern, Rule, RuleError, Rules};
pub use switch::{MaskingSwitch, OFF_LIMIT};
