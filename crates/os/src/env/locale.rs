//! The locale of an interactive terminal: full-screen tools such as `btop` refuse to start without
//! a UTF-8 one, which minimal servers and images do not configure.

use crate::exec::script::dsl::{ArgToken, Command, Expr, ShellIR, Statement};

/// Built into glibc and musl, so it needs no generated locale.
pub const DEFAULT_LOCALE: &str = "C.UTF-8";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocaleVar {
    LcAll,
    LcCtype,
    Lang,
}

impl LocaleVar {
    /// In the order the C library consults them for the character set.
    pub const PRECEDENCE: [Self; 3] = [Self::LcAll, Self::LcCtype, Self::Lang];

    pub const fn name(self) -> &'static str {
        match self {
            Self::LcAll => "LC_ALL",
            Self::LcCtype => "LC_CTYPE",
            Self::Lang => "LANG",
        }
    }
}

/// What the terminal's shell session is asked to run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerminalProgram<'a> {
    LoginShell,
    /// A command line for `sh`.
    Command(&'a str),
}

fn is_utf8(locale: &str) -> bool {
    let codeset = locale.split_once('.').map_or("", |(_, codeset)| codeset);
    let codeset = codeset.split('@').next().unwrap_or_default();
    codeset.eq_ignore_ascii_case("utf-8") || codeset.eq_ignore_ascii_case("utf8")
}

/// Whether the environment behind `lookup` already selects a UTF-8 character set.
pub fn has_utf8_locale(lookup: impl Fn(&str) -> Option<String>) -> bool {
    LocaleVar::PRECEDENCE
        .iter()
        .find_map(|var| lookup(var.name()).filter(|value| !value.is_empty()))
        .is_some_and(|value| is_utf8(&value))
}

/// The locale variables for a shell started with an empty environment: the ones behind `lookup`
/// when they select UTF-8, otherwise `LANG` alone.
pub fn terminal_locale(lookup: impl Fn(&str) -> Option<String>) -> Vec<(LocaleVar, String)> {
    if !has_utf8_locale(&lookup) {
        return vec![(LocaleVar::Lang, DEFAULT_LOCALE.to_owned())];
    }
    LocaleVar::PRECEDENCE
        .into_iter()
        .filter_map(|var| Some((var, lookup(var.name()).filter(|value| !value.is_empty())?)))
        .collect()
}

/// A command line, safe for any login shell, that defaults `LANG` inside the session and then
/// replaces itself with `program`. A `LANG` the server already set is kept.
pub fn default_lang_command(program: TerminalProgram<'_>) -> String {
    let lang = LocaleVar::Lang.name();
    let exec = |args: Vec<ArgToken>| {
        ShellIR::Command(Command {
            name: "exec".into(),
            args,
        })
    };
    let script = ShellIR::Sequence(vec![
        ShellIR::Statement(Statement::VarAssign {
            name: lang.into(),
            val: Box::new(ShellIR::Expr(Expr::Variable(lang.into()))),
            default: Some(DEFAULT_LOCALE.into()),
        }),
        ShellIR::Command(Command {
            name: "export".into(),
            args: vec![ArgToken::Literal(lang.into())],
        }),
        match program {
            TerminalProgram::LoginShell => {
                exec(vec![ArgToken::Variable("SHELL".into()), ArgToken::Literal("-l".into())])
            }
            TerminalProgram::Command(line) => exec(vec![
                ArgToken::Literal("sh".into()),
                ArgToken::Literal("-c".into()),
                ArgToken::Literal(line.into()),
            ]),
        },
    ]);
    ShellIR::Command(Command {
        name: "sh".into(),
        args: vec![ArgToken::Literal("-c".into()), ArgToken::Literal(script.to_bash())],
    })
    .to_bash()
}
