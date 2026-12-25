use std::collections::BTreeMap;

use serde_json::Value;

/// What `{{trigger.*}}` and `{{steps.<id>.*}}` read from.
#[derive(Clone, Debug, Default)]
pub struct Context {
    pub trigger: Value,
    pub steps: BTreeMap<String, Value>,
}

impl Context {
    pub fn new(trigger: Value) -> Self {
        Self {
            trigger,
            steps: BTreeMap::new(),
        }
    }

    /// Makes a finished step readable as `{{steps.<id>.output}}`, `.exit_code` and `.status`.
    pub fn record_step(&mut self, id: &str, status: &str, output: &str, exit_code: Option<i32>) {
        self.steps.insert(
            id.to_string(),
            serde_json::json!({
                "status": status,
                "output": output,
                "exit_code": exit_code,
            }),
        );
    }

    fn lookup(&self, path: &str) -> Option<&Value> {
        let mut parts = path.split('.');
        let mut value = match parts.next()? {
            "trigger" => &self.trigger,
            "steps" => {
                let id = parts.next()?;
                self.steps.get(id)?
            }
            _ => return None,
        };
        for part in parts {
            value = match value {
                Value::Object(map) => map.get(part)?,
                Value::Array(items) => items.get(part.parse::<usize>().ok()?)?,
                _ => return None,
            };
        }
        Some(value)
    }
}

/// Replaces each `{{path}}` with the value it names; an unknown path becomes empty text.
pub fn render(template: &str, context: &Context) -> String {
    let mut output = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(start) = rest.find("{{") {
        output.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        let Some(end) = after.find("}}") else {
            output.push_str(&rest[start..]);
            return output;
        };
        match context.lookup(after[..end].trim()) {
            Some(Value::String(text)) => output.push_str(text),
            Some(Value::Null) | None => {}
            Some(other) => output.push_str(&other.to_string()),
        }
        rest = &after[end + 2..];
    }
    output.push_str(rest);
    output
}

/// Renders a command so that no value can become shell code, wherever the template sits. Each value
/// is assigned to a variable ahead of the command and only that variable is referenced, so a value
/// is never parsed as shell. The author's own text is untouched, including `{{…}}` that names
/// neither `trigger` nor `steps` (as `docker --format '{{.Names}}'` does).
///
/// Text the command hands to a second interpreter (`eval`, `sh -c`, `ssh`) is beyond this.
pub fn render_shell(command: &str, context: &Context) -> String {
    let mut shell = Shell {
        context,
        output: String::with_capacity(command.len()),
        assignments: String::new(),
        values: 0,
        frames: vec![Frame::Code { parens: 0 }],
        heredocs: Vec::new(),
    };
    shell.scan(command);
    shell.assignments + &shell.output
}

#[derive(Clone, Copy)]
enum Frame {
    Code { parens: u32 },
    Backtick,
    Double,
    Single,
    AnsiC,
    Arithmetic { parens: u32 },
    Comment,
}

#[derive(Clone, Copy)]
enum Place {
    Bare,
    Expanding,
    SingleQuoted,
    AnsiQuoted,
    Arithmetic,
    LiteralHeredoc,
}

struct Heredoc {
    delimiter: String,
    quoted: bool,
    strip_tabs: bool,
}

struct Shell<'a> {
    context: &'a Context,
    output: String,
    assignments: String,
    values: usize,
    frames: Vec<Frame>,
    heredocs: Vec<Heredoc>,
}

impl Shell<'_> {
    fn scan(&mut self, mut rest: &str) {
        while !rest.is_empty() {
            let frame = self.frames.last().copied().unwrap_or(Frame::Code { parens: 0 });
            let place = match frame {
                Frame::Code { .. } | Frame::Backtick => Place::Bare,
                Frame::Double | Frame::Comment => Place::Expanding,
                Frame::Single => Place::SingleQuoted,
                Frame::AnsiC => Place::AnsiQuoted,
                Frame::Arithmetic { .. } => Place::Arithmetic,
            };
            if let Some(after) = self.substitute(rest, place) {
                rest = after;
                continue;
            }
            let taken = self.step(frame, rest);
            let (token, after) = rest.split_at(taken);
            self.output.push_str(token);
            rest = after;
            if token == "\n" && !self.heredocs.is_empty() && matches!(frame, Frame::Code { .. } | Frame::Comment) {
                rest = self.bodies(rest);
            }
        }
    }

    /// Moves through the quoting state for the next token of the author's text, answering its length.
    fn step(&mut self, frame: Frame, rest: &str) -> usize {
        let first = rest.chars().next().map_or(0, char::len_utf8);
        let escaped = || first + rest[first..].chars().next().map_or(0, char::len_utf8);
        match frame {
            Frame::Single => {
                if rest.starts_with('\'') {
                    self.frames.pop();
                }
                first
            }
            Frame::AnsiC => {
                if rest.starts_with('\\') {
                    return escaped();
                }
                if rest.starts_with('\'') {
                    self.frames.pop();
                }
                first
            }
            Frame::Comment => {
                if rest.starts_with('\n') {
                    self.frames.pop();
                }
                first
            }
            Frame::Arithmetic { parens } => {
                if parens == 0 && rest.starts_with("))") {
                    self.frames.pop();
                    return 2;
                }
                let depth = match &rest[..first] {
                    "(" => parens + 1,
                    ")" => parens.saturating_sub(1),
                    _ => parens,
                };
                self.replace_top(Frame::Arithmetic { parens: depth });
                first
            }
            _ if rest.starts_with('\\') => escaped(),
            _ if rest.starts_with("$((") => {
                self.frames.push(Frame::Arithmetic { parens: 0 });
                3
            }
            _ if rest.starts_with("$(") => {
                self.frames.push(Frame::Code { parens: 0 });
                2
            }
            _ if rest.starts_with('`') => {
                if matches!(frame, Frame::Backtick) {
                    self.frames.pop();
                } else {
                    self.frames.push(Frame::Backtick);
                }
                1
            }
            Frame::Double => {
                if rest.starts_with('"') {
                    self.frames.pop();
                }
                first
            }
            _ => self.code(frame, rest, first),
        }
    }

    fn code(&mut self, frame: Frame, rest: &str, first: usize) -> usize {
        if rest.starts_with("<<<") {
            return 3;
        }
        if rest.starts_with("<<") {
            return self.heredoc(rest);
        }
        if rest.starts_with("$'") {
            self.frames.push(Frame::AnsiC);
            return 2;
        }
        if rest.starts_with("((") {
            self.frames.push(Frame::Arithmetic { parens: 0 });
            return 2;
        }
        let at_word_start = self
            .output
            .chars()
            .last()
            .is_none_or(|last| last.is_whitespace() || ";&|(".contains(last));
        match &rest[..first] {
            "'" => self.frames.push(Frame::Single),
            "\"" => self.frames.push(Frame::Double),
            "#" if at_word_start => self.frames.push(Frame::Comment),
            "(" => {
                if let Frame::Code { parens } = frame {
                    self.replace_top(Frame::Code { parens: parens + 1 });
                }
            }
            ")" => {
                if let Frame::Code { parens } = frame {
                    if parens > 0 {
                        self.replace_top(Frame::Code { parens: parens - 1 });
                    } else if self.frames.len() > 1 {
                        self.frames.pop();
                    }
                }
            }
            _ => {}
        }
        first
    }

    fn replace_top(&mut self, frame: Frame) {
        if let Some(top) = self.frames.last_mut() {
            *top = frame;
        }
    }

    /// Reads `<<[-] delimiter` and remembers the body that follows the line.
    fn heredoc(&mut self, rest: &str) -> usize {
        let mut after = &rest[2..];
        let strip_tabs = after.starts_with('-');
        if strip_tabs {
            after = &after[1..];
        }
        after = after.trim_start_matches([' ', '\t']);
        let end = after
            .find(|c: char| c.is_whitespace() || ";&|<>()".contains(c))
            .unwrap_or(after.len());
        let word = &after[..end];
        let delimiter: String = word.chars().filter(|c| !"'\"\\".contains(*c)).collect();
        if !delimiter.is_empty() {
            self.heredocs.push(Heredoc {
                quoted: delimiter.len() != word.len(),
                delimiter,
                strip_tabs,
            });
        }
        rest.len() - after.len() + end
    }

    fn bodies<'r>(&mut self, mut rest: &'r str) -> &'r str {
        for heredoc in std::mem::take(&mut self.heredocs) {
            let place = if heredoc.quoted {
                Place::LiteralHeredoc
            } else {
                Place::Expanding
            };
            while !rest.is_empty() {
                let (line, after) = rest.split_at(rest.find('\n').map_or(rest.len(), |end| end + 1));
                rest = after;
                let mut text = line.strip_suffix('\n').unwrap_or(line);
                if heredoc.strip_tabs {
                    text = text.trim_start_matches('\t');
                }
                if text == heredoc.delimiter {
                    self.output.push_str(line);
                    break;
                }
                let mut line = line;
                while !line.is_empty() {
                    if let Some(after) = self.substitute(line, place) {
                        line = after;
                        continue;
                    }
                    let first = line.chars().next().map_or(0, char::len_utf8);
                    self.output.push_str(&line[..first]);
                    line = &line[first..];
                }
            }
        }
        rest
    }

    /// Writes the reference for a template at the start of `rest`, answering what follows it.
    fn substitute<'r>(&mut self, rest: &'r str, place: Place) -> Option<&'r str> {
        let after = rest.strip_prefix("{{")?;
        let end = after.find("}}")?;
        let path = after[..end].trim();
        if !matches!(path.split('.').next(), Some("trigger" | "steps")) {
            return None;
        }
        let value = match self.context.lookup(path) {
            Some(Value::String(text)) => text.replace('\0', ""),
            Some(Value::Null) | None => String::new(),
            Some(other) => other.to_string(),
        };
        match place {
            // Arithmetic evaluates the text of a variable, so only a plain integer may enter it.
            Place::Arithmetic => {
                let number = value.trim().parse::<i64>().unwrap_or_default();
                self.output.push_str(&number.to_string());
            }
            Place::Bare if value.is_empty() => {}
            // Characters no shell context gives a meaning to go in as typed, keeping commands readable.
            // It is also the only way into a quoted heredoc, which expands nothing.
            _ if !value.is_empty() && value.chars().all(|c| c.is_alphanumeric() || "_./:@%+=,-".contains(c)) => {
                self.output.push_str(&value);
            }
            _ => {
                self.values += 1;
                let name = format!("_wf{}", self.values);
                let quoted = value.replace('\'', r"'\''");
                self.assignments.push_str(&format!("{name}='{quoted}'\n"));
                let reference = match place {
                    Place::Bare => format!("\"${{{name}}}\""),
                    Place::SingleQuoted => format!("'\"${{{name}}}\"'"),
                    Place::AnsiQuoted => format!("'\"${{{name}}}\"$'"),
                    _ => format!("${{{name}}}"),
                };
                self.output.push_str(&reference);
            }
        }
        Some(&after[end + 2..])
    }
}
