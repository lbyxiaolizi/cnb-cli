//! `cnb completion` — generate shell completion scripts.

use clap::{Args, ValueEnum};
use clap_complete::{Shell as ClapShell, generate};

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
            Shell::Bash => ClapShell::Bash,
            Shell::Zsh => ClapShell::Zsh,
            Shell::Fish => ClapShell::Fish,
            Shell::PowerShell => ClapShell::PowerShell,
            Shell::Elvish => ClapShell::Elvish,
        }
    }
}

pub fn run(args: &CompletionArgs) -> Result<()> {
    let mut cmd = crate::cli::build();
    let name = cmd.get_name().to_string();
    let mut out = std::io::stdout();
    // clap_complete 4.6 exposes only the free function `generate`; per-shell
    // `Generator` structs are not public. Descriptions ride along in the
    // generated script when the command carries them, so both branches collapse
    // to the same call — `--descriptions` is accepted for gh compatibility.
    let _ = args.descriptions;
    generate(args.shell.to_clap(), &mut cmd, &name, &mut out);
    Ok(())
}

#[cfg(test)]
mod tests {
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
        let mut cmd = crate::cli::build();
        let mut buf = Vec::new();
        generate(ClapShell::Bash, &mut cmd, "cnb", &mut buf);
        let script = String::from_utf8(buf).unwrap();
        assert!(script.contains("cnb"), "script missing binary name");
        assert!(script.contains("complete"), "not a bash completion script");
    }

    #[test]
    fn shell_values_parse_from_cli_spellings() {
        use clap::Parser;
        #[derive(Debug, Parser)]
        struct T {
            #[arg(value_enum)]
            shell: Shell,
        }
        let t = T::parse_from(["x", "zsh"]);
        assert_eq!(t.shell, Shell::Zsh);
    }
}
