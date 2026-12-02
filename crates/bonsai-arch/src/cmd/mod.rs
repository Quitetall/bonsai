//! One module per subcommand.

/// `bonsai blueprint`.
pub mod blueprint;
/// `bonsai check`.
pub mod check;
/// `bonsai graph`.
pub mod graph;
/// `bonsai move`.
pub mod mv;
/// `bonsai place`.
pub mod place;
/// `bonsai tidy`.
pub mod tidy;

/// Output format shared by commands that emit findings.
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum Format {
    Text,
    Json,
    Sarif,
}
