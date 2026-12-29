//! Colours for an interactive bash whose rc files set none up. The stock `root` rc files of Debian
//! and Ubuntu colour the prompt only for `TERM=xterm-color`, unlike the ones ordinary users get.

use crate::exec::script::dsl::{ArgToken, Command, Expr, ShellIR, Statement};

const PROMPT_VAR: &str = "PS1";
/// Keeps the fallback from running again at later prompts, so an `unalias` sticks.
const APPLIED_VAR: &str = "__openoxide_colors";

/// The uncoloured prompts distributions ship. Any other prompt is the user's own and stays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StockPrompt {
    Debian,
    /// [`Debian`](Self::Debian) after its rc file prefixed the window title.
    DebianTitled,
    Alpine,
    RedHat,
    Bash,
}

impl StockPrompt {
    pub const ALL: [Self; 5] = [Self::Debian, Self::DebianTitled, Self::Alpine, Self::RedHat, Self::Bash];

    pub const fn plain(self) -> &'static str {
        match self {
            Self::Debian => r"${debian_chroot:+($debian_chroot)}\u@\h:\w\$ ",
            Self::DebianTitled => r"\[\e]0;\u@\h: \w\a\]${debian_chroot:+($debian_chroot)}\u@\h:\w\$ ",
            Self::Alpine => r"\h:\w\$ ",
            Self::RedHat => r"[\u@\h \W]\$ ",
            Self::Bash => r"\s-\v\$ ",
        }
    }

    /// The same prompt in the colours an ordinary Ubuntu user sees.
    pub const fn colored(self) -> &'static str {
        match self {
            Self::DebianTitled => {
                r"\[\e]0;\u@\h: \w\a\]${debian_chroot:+($debian_chroot)}\[\033[01;32m\]\u@\h\[\033[00m\]:\[\033[01;34m\]\w\[\033[00m\]\$ "
            }
            Self::Debian | Self::Alpine | Self::RedHat | Self::Bash => {
                r"${debian_chroot:+($debian_chroot)}\[\033[01;32m\]\u@\h\[\033[00m\]:\[\033[01;34m\]\w\[\033[00m\]\$ "
            }
        }
    }
}

/// Commands that gain `--color=auto` unless the user already defines them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColoredCommand {
    Ls,
    Grep,
}

impl ColoredCommand {
    pub const ALL: [Self; 2] = [Self::Ls, Self::Grep];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Ls => "ls",
            Self::Grep => "grep",
        }
    }
}

fn command(name: &str, args: Vec<ArgToken>) -> ShellIR {
    ShellIR::Command(Command {
        name: name.into(),
        args,
    })
}

fn literal(value: impl Into<String>) -> ArgToken {
    ArgToken::Literal(value.into())
}

fn assign(name: &str, value: &str) -> ShellIR {
    ShellIR::Statement(Statement::VarAssign {
        name: name.into(),
        val: Box::new(ShellIR::Expr(Expr::Literal(value.into()))),
        default: None,
    })
}

fn when(cond: ShellIR, then_branch: Vec<ShellIR>) -> ShellIR {
    ShellIR::If {
        cond: Box::new(cond),
        then_branch,
        else_branch: None,
    }
}

/// Whether `lookup` (`alias`, `declare -F`) knows nothing under `name`.
fn undefined(lookup: &str, flags: &[&str], name: &str) -> ShellIR {
    let args = flags.iter().copied().chain([name]).map(literal).collect();
    command(lookup, args).stdout_null().stderr_null().failure()
}

/// A `PROMPT_COMMAND` for bash: it runs after every rc file, before the first prompt, and changes
/// only what those left uncoloured. No dotfile is touched.
pub fn color_fallback() -> String {
    let mut steps = vec![
        // Child shells set themselves up.
        command("export", vec![literal("-n"), literal("PROMPT_COMMAND")]),
        assign(APPLIED_VAR, "1"),
    ];
    for prompt in StockPrompt::ALL {
        let is_stock = command(
            "test",
            vec![
                ArgToken::Variable(PROMPT_VAR.into()),
                literal("="),
                literal(prompt.plain()),
            ],
        );
        steps.push(when(is_stock, vec![assign(PROMPT_VAR, prompt.colored())]));
    }
    for colored in ColoredCommand::ALL {
        let name = colored.name();
        let alias = command("alias", vec![literal(format!("{name}={name} --color=auto"))]);
        let unless_function = when(undefined("declare", &["-F"], name), vec![alias]);
        steps.push(when(undefined("alias", &[], name), vec![unless_function]));
    }
    let first_prompt = command("test", vec![literal("-z"), ArgToken::Variable(APPLIED_VAR.into())]);
    when(first_prompt, steps).to_bash()
}
