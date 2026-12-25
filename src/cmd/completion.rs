//! Shell completion script generator: `cnb completion`.

use std::io;

use clap::{Args, ValueEnum};
use clap_complete::Shell as ClapShell;

use crate::cli;
use crate::error::Result;

#[derive(Debug, Args)]
pub struct CompletionArgs {
    /// Shell to generate completions for
    #[arg(value_enum)]
    pub shell: Shell,

    /// Include descriptions in the generated script
    #[arg(long)]
    pub descriptions: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Shell {
    Bash,
    Zsh,
    Fish,
    #[allow(clippy::enum_variant_names)]
    PowerShell,
    Elvish,
}

impl Shell {
    fn to_clap(self) -> ClapShell {
        match self {
            Self::Bash => ClapShell::Bash,
            Self::Zsh => ClapShell::Zsh,
            Self::Fish => ClapShell::Fish,
            Self::PowerShell => ClapShell::PowerShell,
            Self::Elvish => ClapShell::Elvish,
        }
    }
}

pub fn run(args: &CompletionArgs) -> Result<()> {
    use std::io::Write;

    let mut cmd = cli::build();
    let name = cmd.get_name().to_string();
    // clap_complete only exposes `generate`, which emits descriptions when present; `--descriptions` stays for gh compatibility
    let _ = args.descriptions;
    let mut buf = Vec::new();
    clap_complete::generate(args.shell.to_clap(), &mut cmd, &name, &mut buf);
    let stdout = io::stdout();
    let mut out = stdout.lock();
    match out.write_all(&buf).and_then(|()| out.flush()) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == io::ErrorKind::BrokenPipe => Ok(()),
        Err(err) => Err(err.into()),
    }
}

#[cfg(test)]
mod tests {
    use clap::Parser;

    use super::*;

    #[test]
    fn every_shell_maps_to_a_generator() {
        for shell in [
            Shell::Bash,
            Shell::Zsh,
            Shell::Fish,
            Shell::PowerShell,
            Shell::Elvish,
        ] {
            let _ = shell.to_clap();
        }
    }

    #[test]
    fn generated_bash_script_mentions_the_binary() {
        let mut cmd = cli::build();
        let mut buf = Vec::new();
        clap_complete::generate(ClapShell::Bash, &mut cmd, "cnb", &mut buf);
        let script = String::from_utf8(buf).unwrap();
        assert!(script.contains("cnb"));
        assert!(script.contains("complete"));
    }

    #[test]
    fn shell_values_parse_from_cli_spellings() {
        #[derive(Debug, Parser)]
        struct T {
            #[arg(value_enum)]
            shell: Shell,
        }
        assert_eq!(T::parse_from(["x", "zsh"]).shell, Shell::Zsh);
    }
}
