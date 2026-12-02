//! One module per subcommand.

/// `bonsai check`.
pub mod check;

/// Output format shared by commands that emit findings.
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum Format {
    Text,
    Json,
    Sarif,
}
