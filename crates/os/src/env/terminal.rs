//! What an interactive terminal tells programs about its colours. `sshd` and the login chain supply
//! these over SSH; a shell started with an empty environment has to be given them.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorVar {
    Term,
    ColorTerm,
    CliColor,
}

impl ColorVar {
    pub const ALL: [Self; 3] = [Self::Term, Self::ColorTerm, Self::CliColor];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Term => "TERM",
            Self::ColorTerm => "COLORTERM",
            Self::CliColor => "CLICOLOR",
        }
    }

    /// What the panel's terminal emulator supports.
    pub const fn value(self) -> &'static str {
        match self {
            Self::Term => "xterm-256color",
            Self::ColorTerm => "truecolor",
            Self::CliColor => "1",
        }
    }
}
