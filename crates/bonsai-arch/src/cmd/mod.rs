//! One module per subcommand.

/// `bonsai diff` and `bonsai apply`.
pub mod alias;
/// `bonsai blueprint`.
pub mod blueprint;
/// `bonsai check`.
pub mod check;
mod dead;
/// `bonsai docs`.
pub mod docs;
/// `bonsai ffi`.
pub mod ffi;
/// `bonsai graph`.
pub mod graph;
/// `bonsai hook`.
pub mod hook;
/// `bonsai index`.
pub mod index;
mod index_gen;
/// `bonsai init`.
pub mod init;
/// `bonsai lean`.
pub mod lean;
mod lean_text;
/// `bonsai move`.
pub mod mv;
/// `bonsai place`.
pub mod place;
/// `bonsai stat`.
pub mod stat;
/// `bonsai tidy`.
pub mod tidy;
/// `bonsai tree`.
pub mod tree;
mod treeview;

/// Output format shared by commands that emit findings.
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum Format {
    Text,
    Json,
    Sarif,
}
