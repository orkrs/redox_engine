//! Typed console commands (F5-10).
//!
//! Pattern after BRUTAL's `TerminalInterface` (attribute-declared commands
//! with typed positional arguments, parsed by a quote-aware tokenizer),
//! written from scratch for RedOx. BRUTAL left vectors as a TODO in its
//! `Convert.ChangeType` parsing; [`ArgType::Vec3`] here is our extension.
//!
//! The parser and specs are deliberately UI-free so they are unit-testable
//! headless: the console panel collects a line, the host parses it with
//! [`split_command`]/[`parse_args`], then translates the validated call to
//! an existing command id (see `redox_editor`'s host glue). Argument
//! validation lives here; dispatch stays with the host command registry.

/// Type of one positional console argument.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArgType {
    /// Free-form string token (quote it to embed spaces).
    Str,
    /// Signed 64-bit integer.
    Int,
    /// 64-bit float.
    Float,
    /// `true/false/1/0/yes/no` (case-insensitive).
    Bool,
    /// Three floats: `1,2,3` or `[1 2 3]`.
    Vec3,
    /// One of a fixed set of literal variants (exact, lowercase).
    Enum(&'static [&'static str]),
}

impl ArgType {
    /// Short human name used in help and error messages.
    pub fn name(self) -> &'static str {
        match self {
            ArgType::Str => "string",
            ArgType::Int => "int",
            ArgType::Float => "float",
            ArgType::Bool => "bool",
            ArgType::Vec3 => "vec3",
            ArgType::Enum(_) => "choice",
        }
    }

    fn render_usage(self) -> String {
        match self {
            ArgType::Enum(variants) => variants.join("|"),
            other => other.name().to_string(),
        }
    }
}

/// A parsed argument value.
#[derive(Clone, Debug, PartialEq)]
pub enum ArgValue {
    /// String token.
    Str(String),
    /// Integer token.
    Int(i64),
    /// Float token.
    Float(f64),
    /// Boolean token.
    Bool(bool),
    /// Vec3 token.
    Vec3([f32; 3]),
    /// Enum variant actually supplied (or the default).
    Enum(String),
}

impl ArgValue {
    /// Vec3 components, or zeroes for other variants.
    pub fn as_vec3(&self) -> [f32; 3] {
        match self {
            ArgValue::Vec3(v) => *v,
            _ => [0.0; 3],
        }
    }

    /// Integer value, or 0 for other variants.
    pub fn as_int(&self) -> i64 {
        match self {
            ArgValue::Int(v) => *v,
            _ => 0,
        }
    }

    /// Text of Str/Enum values, empty string otherwise.
    pub fn as_str(&self) -> &str {
        match self {
            ArgValue::Str(s) | ArgValue::Enum(s) => s,
            _ => "",
        }
    }
}

/// Declaration of one positional argument.
#[derive(Clone, Debug)]
pub struct ArgSpec {
    /// Argument name shown in help and error messages.
    pub name: &'static str,
    /// Expected token type.
    pub ty: ArgType,
    /// Whether a token must be supplied.
    pub required: bool,
    /// Value used when the token is omitted (optional args only).
    pub default: Option<ArgValue>,
}

impl ArgSpec {
    /// A mandatory argument.
    pub const fn required(name: &'static str, ty: ArgType) -> Self {
        Self {
            name,
            ty,
            required: true,
            default: None,
        }
    }

    /// An optional argument with a default value.
    pub const fn optional(name: &'static str, ty: ArgType, default: ArgValue) -> Self {
        Self {
            name,
            ty,
            required: false,
            default: Some(default),
        }
    }
}

/// Declaration of one typed console command.
#[derive(Clone, Debug)]
pub struct ConsoleCommandSpec {
    /// Command name typed by the user (also the dispatch key on the host).
    pub id: &'static str,
    /// One-line description for `help`.
    pub description: &'static str,
    /// Positional arguments.
    pub args: &'static [ArgSpec],
}

impl ConsoleCommandSpec {
    /// Usage fragment, e.g. `shading <mode: lit|unlit>`.
    pub fn usage(&self) -> String {
        let mut out = self.id.to_string();
        for arg in self.args {
            if arg.required {
                out.push_str(&format!(" <{}: {}>", arg.name, arg.ty.render_usage()));
            } else {
                out.push_str(&format!(" [{}: {}]", arg.name, arg.ty.render_usage()));
            }
        }
        out
    }
}

/// Splits one console line into the command name and argument tokens.
///
/// Whitespace separates tokens; single/double quotes group spaces (backslash
/// escapes the next char inside double quotes); a `[...]` group is one token
/// (so `[1 2 3]` survives as a Vec3 argument). Returns `Ok(None)` for a blank
/// line. An unterminated quote or bracket is an error.
pub fn split_command(line: &str) -> Result<Option<(String, Vec<String>)>, String> {
    let tokens = tokenize(line)?;
    match tokens.split_first() {
        None => Ok(None),
        Some((name, args)) => Ok(Some((name.clone(), args.to_vec()))),
    }
}

fn tokenize(line: &str) -> Result<Vec<String>, String> {
    let mut tokens = Vec::new();
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if c.is_whitespace() {
            continue;
        }
        let mut token = String::new();
        if c == '[' {
            // Bracket group (Vec3 literal): keep spaces until ']'.
            token.push(c);
            let mut closed = false;
            for inner in chars.by_ref() {
                token.push(inner);
                if inner == ']' {
                    closed = true;
                    break;
                }
            }
            if !closed {
                return Err("unterminated '[' in command line".to_string());
            }
        } else if c == '"' || c == '\'' {
            let quote = c;
            let mut closed = false;
            while let Some(inner) = chars.next() {
                if quote == '"' && inner == '\\' {
                    match chars.next() {
                        Some(escaped) => token.push(escaped),
                        None => break,
                    }
                    continue;
                }
                if inner == quote {
                    closed = true;
                    break;
                }
                token.push(inner);
            }
            if !closed {
                return Err(format!("unterminated quote '{quote}' in command line"));
            }
            // A quoted segment may be followed by unquoted tail characters
            // (`"a"b` -> `ab`); keep consuming until whitespace.
            while let Some(&next) = chars.peek() {
                if next.is_whitespace() {
                    break;
                }
                token.push(chars.next().expect("peeked char"));
            }
        } else {
            token.push(c);
            while let Some(&next) = chars.peek() {
                if next.is_whitespace() {
                    break;
                }
                token.push(chars.next().expect("peeked char"));
            }
        }
        tokens.push(token);
    }
    Ok(tokens)
}

/// Parses `tokens` against `spec`, filling defaults for omitted optional
/// arguments. The result aligns index-for-index with `spec.args`.
pub fn parse_args(spec: &ConsoleCommandSpec, tokens: &[String]) -> Result<Vec<ArgValue>, String> {
    if tokens.len() > spec.args.len() {
        return Err(format!(
            "too many arguments for '{}': expected at most {}, got {}",
            spec.id,
            spec.args.len(),
            tokens.len()
        ));
    }
    let mut values = Vec::with_capacity(spec.args.len());
    for (index, arg) in spec.args.iter().enumerate() {
        match tokens.get(index) {
            Some(token) => values.push(
                parse_value(arg.ty, token)
                    .map_err(|err| format!("invalid {} argument '{}': {err}", arg.name, token))?,
            ),
            None if arg.required => {
                return Err(format!(
                    "missing required argument '{}' of type {}",
                    arg.name,
                    arg.ty.name()
                ));
            }
            None => values.push(
                arg.default
                    .clone()
                    .unwrap_or_else(|| ArgValue::Str(String::new())),
            ),
        }
    }
    Ok(values)
}

fn parse_value(ty: ArgType, token: &str) -> Result<ArgValue, String> {
    match ty {
        ArgType::Str => Ok(ArgValue::Str(token.to_string())),
        ArgType::Int => token
            .parse::<i64>()
            .map(ArgValue::Int)
            .map_err(|_| "expected an integer".to_string()),
        ArgType::Float => token
            .parse::<f64>()
            .map(ArgValue::Float)
            .map_err(|_| "expected a number".to_string()),
        ArgType::Bool => match token.to_ascii_lowercase().as_str() {
            "true" | "1" | "yes" => Ok(ArgValue::Bool(true)),
            "false" | "0" | "no" => Ok(ArgValue::Bool(false)),
            _ => Err("expected true/false".to_string()),
        },
        ArgType::Vec3 => parse_vec3(token).map(ArgValue::Vec3),
        ArgType::Enum(variants) => {
            if variants.contains(&token) {
                Ok(ArgValue::Enum(token.to_string()))
            } else {
                Err(format!("expected one of: {}", variants.join(", ")))
            }
        }
    }
}

fn parse_vec3(token: &str) -> Result<[f32; 3], String> {
    let inner = token
        .strip_prefix('[')
        .and_then(|t| t.strip_suffix(']'))
        .unwrap_or(token);
    let parts: Vec<&str> = inner
        .split(|c: char| c.is_whitespace() || c == ',')
        .filter(|p| !p.is_empty())
        .collect();
    if parts.len() != 3 {
        return Err(format!(
            "expected 3 components like 1,2,3 or [1 2 3], got {}",
            parts.len()
        ));
    }
    let mut out = [0f32; 3];
    for (i, part) in parts.iter().enumerate() {
        out[i] = part
            .parse::<f32>()
            .map_err(|_| format!("component '{part}' is not a number"))?;
    }
    Ok(out)
}

/// Renders `help` output: typed specs first, then argument-less registry ids
/// (`(id, label)` pairs from `CommandRegistry::entries`).
pub fn format_help(specs: &[ConsoleCommandSpec], registry: &[(&str, &str)]) -> String {
    let mut out = String::from("Available commands:\n");
    for spec in specs {
        out.push_str(&format!("  {} - {}\n", spec.usage(), spec.description));
    }
    if !registry.is_empty() {
        out.push_str("Registry commands (no arguments):\n");
        for (id, label) in registry {
            out.push_str(&format!("  {id} - {label}\n"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    static SHADE_ARGS: &[ArgSpec] = &[
        ArgSpec::required("mode", ArgType::Enum(&["lit", "unlit", "depth"])),
        ArgSpec::optional("speed", ArgType::Float, ArgValue::Float(1.0)),
    ];
    static SHADE: ConsoleCommandSpec = ConsoleCommandSpec {
        id: "shading",
        description: "set viewport shading",
        args: SHADE_ARGS,
    };

    fn toks(parts: &[&str]) -> Vec<String> {
        parts.iter().map(|p| p.to_string()).collect()
    }

    #[test]
    fn splits_name_and_quoted_args() {
        let (name, args) = split_command("goto \"my entity\" 42").unwrap().unwrap();
        assert_eq!(name, "goto");
        assert_eq!(args, toks(&["my entity", "42"]));

        let (_, args) = split_command(r#"say "a \"b\" c" tail"#).unwrap().unwrap();
        assert_eq!(args, toks(&["a \"b\" c", "tail"]));

        assert_eq!(split_command("   ").unwrap(), None);
        assert!(split_command("open \"unterminated").is_err());
    }

    #[test]
    fn bracket_group_is_one_token() {
        let (_, args) = split_command("teleport [1 2 3]").unwrap().unwrap();
        assert_eq!(args, toks(&["[1 2 3]"]));
        assert!(split_command("teleport [1 2").is_err());
    }

    #[test]
    fn parses_typed_args_and_defaults() {
        let values = parse_args(&SHADE, &toks(&["depth"])).unwrap();
        assert_eq!(
            values,
            vec![ArgValue::Enum("depth".into()), ArgValue::Float(1.0)]
        );
        let values = parse_args(&SHADE, &toks(&["lit", "2.5"])).unwrap();
        assert_eq!(values[1], ArgValue::Float(2.5));
    }

    #[test]
    fn vec3_accepts_commas_and_brackets() {
        static SPEC: ConsoleCommandSpec = ConsoleCommandSpec {
            id: "teleport",
            description: "move",
            args: &[ArgSpec::required("pos", ArgType::Vec3)],
        };
        assert_eq!(
            parse_args(&SPEC, &toks(&["1,2,3"])).unwrap()[0].as_vec3(),
            [1.0, 2.0, 3.0]
        );
        assert_eq!(
            parse_args(&SPEC, &toks(&["[1 2.5 -3]"])).unwrap()[0].as_vec3(),
            [1.0, 2.5, -3.0]
        );
        assert!(parse_args(&SPEC, &toks(&["1,2"])).is_err());
        assert!(parse_args(&SPEC, &toks(&["1,x,3"])).is_err());
    }

    #[test]
    fn scalar_types_reject_garbage() {
        static SPEC: ConsoleCommandSpec = ConsoleCommandSpec {
            id: "cfg",
            description: "cfg",
            args: &[
                ArgSpec::required("count", ArgType::Int),
                ArgSpec::required("enabled", ArgType::Bool),
            ],
        };
        assert!(parse_args(&SPEC, &toks(&["nope", "true"])).is_err());
        assert!(parse_args(&SPEC, &toks(&["1", "maybe"])).is_err());
        let ok = parse_args(&SPEC, &toks(&["-7", "YES"])).unwrap();
        assert_eq!(ok[0], ArgValue::Int(-7));
        assert_eq!(ok[1], ArgValue::Bool(true));
    }

    #[test]
    fn missing_and_extra_arguments_are_errors() {
        let missing = parse_args(&SHADE, &[]).unwrap_err();
        assert!(
            missing.contains("missing required argument 'mode'"),
            "{missing}"
        );
        let extra = parse_args(&SHADE, &toks(&["lit", "1", "2"])).unwrap_err();
        assert!(extra.contains("too many arguments"), "{extra}");
        let bad_enum = parse_args(&SHADE, &toks(&["wire"])).unwrap_err();
        assert!(bad_enum.contains("expected one of"), "{bad_enum}");
    }

    #[test]
    fn help_lists_specs_and_registry_ids() {
        let text = format_help(&[SHADE.clone()], &[("create_entity", "Create Entity")]);
        assert!(text.contains("shading <mode: lit|unlit|depth>"), "{text}");
        assert!(text.contains("create_entity - Create Entity"), "{text}");
    }
}
