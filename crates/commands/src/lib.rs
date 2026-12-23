//! Built-in and custom slash commands from Markdown.
//!
//! Built-ins live in [`builtin`]; custom commands are Markdown files scanned
//! from `~/.nonius/commands` and `<workspace>/.nonius/commands` (project wins).
//! [`parser`] turns `/name args` into an invocation and expands the body.

pub mod builtin;
pub mod custom;
pub mod parser;

pub use custom::{CommandIndex, CommandRoot, CommandWarning, CustomCommand};
pub use parser::{expand_arguments, parse_invocation, Invocation};
