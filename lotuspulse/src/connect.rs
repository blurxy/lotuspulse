use jsonc_parser::{
    ParseOptions,
    cst::{CstInputValue as Json, CstNode, CstObject, CstObjectProp, CstRootNode},
};
use lotuspulse_core::Result;
use std::{
    env, fs,
    io::{self, Write},
    path::{Path, PathBuf},
    process::Command,
};
use toml_edit::{DocumentMut, Item, TableLike};

mod probe;

const NAME: &str = "lotuspulse";
const EXE: &str = "lotuspulse-mcp.exe";
const NO_WINDOW: u32 = 0x0800_0000;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Client {
    Codex,
    Claude,
    Desktop,
    OpenCode,
    Antigravity,
    Cursor,
    VSCode,
    T3,
}

impl Client {
    pub const ALL: [Self; 8] = [
        Self::Codex,
        Self::Claude,
        Self::Desktop,
        Self::OpenCode,
        Self::Antigravity,
        Self::Cursor,
        Self::VSCode,
        Self::T3,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Codex => "Codex",
            Self::Claude => "Claude Code",
            Self::Desktop => "Claude Desktop",
            Self::OpenCode => "OpenCode",
            Self::Antigravity => "Antigravity",
            Self::Cursor => "Cursor",
            Self::VSCode => "VS Code",
            Self::T3 => "T3 Code",
        }
    }

    pub fn glyph(self) -> &'static str {
        match self {
            Self::Codex => "Cx",
            Self::Claude => "Cc",
            Self::Desktop => "Cd",
            Self::OpenCode => "Oc",
            Self::Antigravity => "Ag",
            Self::Cursor => "Cu",
            Self::VSCode => "Vs",
            Self::T3 => "T3",
        }
    }

    fn registry(self) -> &'static str {
        match self {
            Self::Codex => "mcp_servers",
            Self::OpenCode => "mcp",
            Self::VSCode => "servers",
            _ => "mcpServers",
        }
    }

    pub fn key(self) -> String {
        format!("{}.{NAME}", self.registry())
    }

    pub fn path(self) -> Option<PathBuf> {
        let home = || env::var_os("USERPROFILE").map(PathBuf::from);
        let roaming = || env::var_os("APPDATA").map(PathBuf::from);
        let override_dir = |key| {
            env::var_os(key)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        };
        Some(match self {
            Self::Codex => override_dir("CODEX_HOME")
                .or_else(|| Some(home()?.join(".codex")))?
                .join("config.toml"),
            Self::Claude => override_dir("CLAUDE_CONFIG_DIR")
                .or_else(home)?
                .join(".claude.json"),
            Self::Desktop => roaming()?.join(r"Claude\claude_desktop_config.json"),
            Self::OpenCode => override_dir("OPENCODE_CONFIG_DIR")
                .or_else(|| override_dir("XDG_CONFIG_HOME").map(|p| p.join("opencode")))
                .or_else(|| Some(home()?.join(r".config\opencode")))?
                .join("opencode.json"),
            Self::Antigravity => home()?.join(r".gemini\config\mcp_config.json"),
            Self::Cursor => home()?.join(r".cursor\mcp.json"),
            Self::VSCode => roaming()?.join(r"Code\User\mcp.json"),
            Self::T3 => home()?.join(r".t3\userdata\settings.json"),
        })
    }

    fn cli(self) -> Option<PathBuf> {
        let commands: &[&str] = match self {
            Self::Codex => &["codex.exe", "codex.cmd"],
            Self::Claude => &["claude.exe", "claude.cmd"],
            Self::OpenCode => &["opencode.exe", "opencode.cmd"],
            Self::Antigravity => &["agy.exe", "antigravity.exe", "antigravity.cmd"],
            Self::Cursor => &["cursor.exe", "cursor.cmd"],
            Self::VSCode => &["code.exe", "code.cmd"],
            _ => return None,
        };
        let dirs = env::var_os("PATH")?;
        env::split_paths(&dirs)
            .filter(|p| p.is_absolute())
            .flat_map(|dir| commands.iter().map(move |name| dir.join(name)))
            .find(|path| path.is_file())
    }

    fn installed(self, path: &Path) -> bool {
        if path.exists() || self.cli().is_some() {
            return true;
        }
        let local = env::var_os("LOCALAPPDATA").map(PathBuf::from);
        let programs = env::var_os("ProgramFiles").map(PathBuf::from);
        let relative: &[&str] = match self {
            Self::Codex => &[r"Programs\Codex\Codex.exe"],
            Self::Desktop => &[
                r"AnthropicClaude\claude.exe",
                r"Programs\Claude\Claude.exe",
                r"Claude\Update.exe",
            ],
            Self::Cursor => &[r"Programs\cursor\Cursor.exe", r"cursor\Cursor.exe"],
            Self::VSCode => &[
                r"Programs\Microsoft VS Code\Code.exe",
                r"Microsoft VS Code\Code.exe",
            ],
            Self::Antigravity => &[
                r"Programs\Antigravity\Antigravity.exe",
                r"Antigravity\Antigravity.exe",
            ],
            Self::T3 => &[r"Programs\T3 Code\T3 Code.exe"],
            _ => &[],
        };
        [local, programs]
            .into_iter()
            .flatten()
            .any(|base| relative.iter().any(|part| base.join(part).is_file()))
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum State {
    Absent,
    Ready,
    Current,
    Stale,
    Error,
}

#[derive(Clone)]
pub struct Row {
    pub client: Client,
    pub state: State,
    pub detail: &'static str,
    pub restart: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Change {
    Connect,
    Update,
    Remove,
}

pub fn binary() -> Result<PathBuf> {
    Ok(env::current_exe()?.with_file_name(EXE))
}

fn same_path(a: &str, b: &Path) -> bool {
    let normalize = |s: &str| {
        s.trim_start_matches(r"\\?\")
            .replace('/', "\\")
            .to_lowercase()
    };
    b.to_str().is_some_and(|b| normalize(a) == normalize(b))
}

#[derive(Default)]
struct Registration {
    command: Option<String>,
    disabled: bool,
    plain_environment: bool,
    args: Vec<String>,
}

impl Registration {
    fn state(&self, exe: &Path) -> State {
        match &self.command {
            Some(command) if same_path(command, exe) && !self.disabled => State::Current,
            Some(_) => State::Stale,
            None => State::Error,
        }
    }
}

fn parse_json(client: Client, input: &str) -> Result<CstRootNode> {
    let jsonc = matches!(client, Client::VSCode | Client::OpenCode | Client::Cursor);
    let root = CstRootNode::parse(
        input,
        &ParseOptions {
            allow_comments: jsonc,
            allow_trailing_commas: jsonc,
            allow_loose_object_property_names: false,
            allow_missing_commas: false,
            allow_single_quoted_strings: false,
            allow_hexadecimal_numbers: false,
            allow_unary_plus_numbers: false,
            allow_bare_decimal_point_numbers: false,
            allow_non_finite_numbers: false,
            allow_extended_string_escapes: false,
        },
    )
    .map_err(|_| "Invalid JSON. Correct the configuration and retry.")?;
    if root.object_value().is_none() {
        return Err("Expected a JSON object. Correct the configuration and retry.".into());
    }
    Ok(root)
}

fn property(object: &CstObject, key: &str) -> Result<Option<CstObjectProp>> {
    let mut matches = object
        .properties()
        .into_iter()
        .filter(|property| property.decoded_name().as_deref() == Some(key));
    let first = matches.next();
    if matches.next().is_some() {
        return Err("Duplicate configuration key. Resolve it and retry.".into());
    }
    Ok(first)
}

fn object(property: CstObjectProp) -> Result<CstObject> {
    property
        .object_value()
        .ok_or_else(|| "Expected an object in the LotusPulse configuration.".into())
}

fn json_registry(client: Client, root: &CstRootNode) -> Result<Option<CstObject>> {
    let root = root.object_value().ok_or("Expected a JSON object.")?;
    property(&root, client.registry())?.map(object).transpose()
}

fn json_entry(client: Client, root: &CstRootNode) -> Result<Option<CstObject>> {
    match json_registry(client, root)? {
        Some(registry) => property(&registry, NAME)?.map(object).transpose(),
        None => Ok(None),
    }
}

fn json_string(node: Option<CstNode>) -> Result<String> {
    node.and_then(|value| value.as_string_lit())
        .and_then(|value| value.decoded_value().ok())
        .ok_or_else(|| "Expected a command or argument string.".into())
}

fn json_strings(property: CstObjectProp) -> Result<Vec<String>> {
    property
        .array_value()
        .ok_or("Expected a command or argument array.")?
        .elements()
        .into_iter()
        .map(|node| json_string(Some(node)))
        .collect()
}

fn json_flag(entry: &CstObject, key: &str) -> Result<Option<bool>> {
    property(entry, key)?
        .map(|prop| {
            prop.value()
                .and_then(|v| v.as_boolean_lit())
                .map(|v| v.value())
                .ok_or_else(|| "Expected a boolean connection setting.".into())
        })
        .transpose()
}

fn json_registration(client: Client, entry: CstObject) -> Result<Registration> {
    let entry = if client == Client::T3 {
        object(
            property(&entry, "transport")?
                .ok_or("Missing T3 transport. Use the T3 registry to configure it.")?,
        )?
    } else {
        entry
    };
    let cmd = property(&entry, "command")?;
    let mut args = Vec::new();
    let command = if client == Client::OpenCode {
        if let Some(cmd) = cmd {
            args = json_strings(cmd)?;
            if args.is_empty() {
                return Err("The OpenCode command is empty.".into());
            }
            Some(args.remove(0))
        } else {
            None
        }
    } else {
        args = property(&entry, "args")?
            .map(json_strings)
            .transpose()?
            .unwrap_or_default();
        cmd.map(|cmd| json_string(cmd.value())).transpose()?
    };
    if let Some(kind) = property(&entry, "type")? {
        let kind = json_string(kind.value())?;
        let expected = if client == Client::OpenCode {
            "local"
        } else {
            "stdio"
        };
        if kind != expected && command.is_some() {
            return Err("The existing LotusPulse transport is incompatible.".into());
        }
    }
    let mut plain_environment = property(&entry, "cwd")?.is_none();
    for key in ["env", "environment", "envFile"] {
        if let Some(prop) = property(&entry, key)? {
            plain_environment &= prop
                .object_value()
                .is_some_and(|o| o.properties().is_empty());
        }
    }
    Ok(Registration {
        command,
        args,
        plain_environment,
        disabled: json_flag(&entry, "enabled")? == Some(false)
            || json_flag(&entry, "disabled")? == Some(true),
    })
}

fn parse_toml(input: &str) -> Result<DocumentMut> {
    input
        .parse()
        .map_err(|_| "Invalid TOML. Correct the configuration and retry.".into())
}

fn table(item: &Item) -> Result<&dyn TableLike> {
    item.as_table_like()
        .ok_or_else(|| "Expected a TOML table in the LotusPulse configuration.".into())
}

fn toml_registration(document: &DocumentMut) -> Result<Option<Registration>> {
    let Some(registry) = document.get(Client::Codex.registry()) else {
        return Ok(None);
    };
    let Some(entry) = table(registry)?.get(NAME) else {
        return Ok(None);
    };
    let entry = table(entry)?;
    let command = entry
        .get("command")
        .map(|v| {
            v.as_str()
                .map(str::to_owned)
                .ok_or("Expected a Codex command string.")
        })
        .transpose()?;
    let args = entry
        .get("args")
        .map(|args| {
            args.as_array()
                .ok_or("Expected a Codex argument array.")?
                .iter()
                .map(|arg| {
                    arg.as_str()
                        .map(str::to_owned)
                        .ok_or("Expected a Codex argument string.")
                })
                .collect::<std::result::Result<Vec<_>, _>>()
        })
        .transpose()?
        .unwrap_or_default();
    let enabled = entry
        .get("enabled")
        .map(|v| {
            v.as_bool()
                .ok_or("Expected a boolean Codex connection setting.")
        })
        .transpose()?;
    Ok(Some(Registration {
        command,
        args,
        disabled: enabled == Some(false),
        plain_environment: ["env", "env_vars", "cwd"].into_iter().all(|key| {
            entry.get(key).is_none_or(|value| {
                value.as_table_like().is_some_and(|t| t.is_empty())
                    || value.as_array().is_some_and(|a| a.is_empty())
            })
        }),
    }))
}

fn read_registration(client: Client, input: &str) -> Result<Option<Registration>> {
    let input = input.trim_start_matches('\u{feff}');
    if client == Client::Codex {
        return toml_registration(&parse_toml(input)?);
    }
    let root = parse_json(client, input)?;
    json_entry(client, &root)?
        .map(|entry| json_registration(client, entry))
        .transpose()
}

fn read(path: &Path) -> Result<Option<String>> {
    match fs::read_to_string(path) {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err("The configuration file could not be read as UTF-8.".into()),
    }
}

fn inspect(client: Client, path: &Path, exe: &Path, installed: bool, verify: bool) -> Result<Row> {
    let mut row = Row {
        client,
        state: State::Absent,
        detail: "Not installed on this PC",
        restart: false,
    };
    if installed {
        let input = read(path)?;
        let registration = input
            .as_deref()
            .map(|value| read_registration(client, value))
            .transpose()?
            .flatten();
        match registration {
            None => {
                row.state = State::Ready;
                row.detail = "LotusPulse isn’t connected";
            }
            Some(registration) => {
                row.state = registration.state(exe);
                row.detail = match row.state {
                    State::Current if verify => match probe::status(exe, &registration) {
                        Ok(()) => "✓ Connected",
                        Err(error) => {
                            row.state = State::Error;
                            match error.to_string().as_str() {
                                "The installed LotusPulse MCP executable is missing." => {
                                    "LotusPulse MCP executable is missing"
                                }
                                "The client supplies a custom working directory or environment. Check lotus_status in that client." => {
                                    "Custom environment · check in the app"
                                }
                                "lotus_status did not return a reading. Check that LotusPulse is sampling." => {
                                    "No reading yet · retry"
                                }
                                _ => "lotus_status failed · retry",
                            }
                        }
                    },
                    State::Current => "Configured · check pending",
                    State::Stale if registration.disabled => {
                        "LotusPulse disabled · update to enable"
                    }
                    State::Stale => "Switch to this install’s MCP",
                    _ => "LotusPulse has a non-stdio registration. Review the config.",
                };
            }
        }
    }
    Ok(row)
}

pub fn detect(client: Client, exe: &Path) -> Row {
    let result = client
        .path()
        .ok_or("The Windows user profile is unavailable.".into())
        .and_then(|path| inspect(client, &path, exe, client.installed(&path), true));
    result.unwrap_or_else(|error| Row {
        client,
        state: State::Error,
        detail: safe_error(error.as_ref()),
        restart: false,
    })
}

fn safe_error(error: &(dyn std::error::Error + Send + Sync)) -> &'static str {
    // Only fixed messages are surfaced. Config text and command output can contain secrets.
    let desc = error.to_string();
    if desc.starts_with("Invalid JSON") || desc.starts_with("Invalid TOML") {
        "Malformed configuration · retry after fixing"
    } else if desc.starts_with("Duplicate") {
        "Duplicate configuration key. Resolve it and retry."
    } else {
        "The LotusPulse configuration could not be read. Review it and retry."
    }
}

fn edit_toml(input: &str, command: &str, change: Change, cli: Option<&str>) -> Result<String> {
    let mut doc = parse_toml(input)?;
    let key = Client::Codex.registry();
    match change {
        Change::Connect => {
            let mut entry = toml_edit::Table::new();
            entry.insert("command", toml_edit::value(cli.unwrap_or(command)));
            if !doc.contains_key(key) {
                let mut registry = toml_edit::Table::new();
                registry.set_implicit(true);
                doc.insert(key, Item::Table(registry));
            }
            doc.get_mut(key)
                .and_then(Item::as_table_like_mut)
                .ok_or("Expected a Codex MCP table.")?
                .insert(NAME, Item::Table(entry));
        }
        Change::Update => {
            let entry = doc[key][NAME]
                .as_table_like_mut()
                .ok_or("Missing LotusPulse table.")?;
            let current = entry
                .get_mut("command")
                .ok_or("Missing LotusPulse command.")?;
            let decor = current
                .as_value()
                .ok_or("Expected a LotusPulse command value.")?
                .decor()
                .clone();
            *current = toml_edit::value(command);
            *current.as_value_mut().unwrap().decor_mut() = decor;
            if let Some(enabled) = entry.get_mut("enabled").and_then(Item::as_value_mut)
                && enabled.as_bool() == Some(false)
            {
                let decor = enabled.decor().clone();
                *enabled = true.into();
                *enabled.decor_mut() = decor;
            }
        }
        Change::Remove => {
            doc.get_mut(key)
                .and_then(Item::as_table_like_mut)
                .ok_or("Expected a Codex MCP table.")?
                .remove(NAME);
        }
    }
    Ok(doc.to_string())
}

fn new_json(client: Client, command: &str) -> Json {
    let fields = match client {
        Client::OpenCode => vec![
            ("type".into(), "local".into()),
            ("command".into(), Json::Array(vec![command.into()])),
            ("enabled".into(), true.into()),
        ],
        Client::Claude | Client::Antigravity | Client::VSCode => vec![
            ("type".into(), "stdio".into()),
            ("command".into(), command.into()),
            ("args".into(), Json::Array(Vec::new())),
        ],
        _ => vec![
            ("command".into(), command.into()),
            ("args".into(), Json::Array(Vec::new())),
        ],
    };
    Json::Object(fields)
}

fn edit_json(
    client: Client,
    input: &str,
    command: &str,
    change: Change,
    cli: Option<&str>,
) -> Result<String> {
    let config = parse_json(client, input)?;
    let root = config.object_value().unwrap();
    let key = client.registry();
    match change {
        Change::Connect => {
            let entry = new_json(client, cli.unwrap_or(command));
            if let Some(registry) = json_registry(client, &config)? {
                registry.append(NAME, entry);
            } else {
                root.append(key, Json::Object(vec![(NAME.into(), entry)]));
            }
        }
        Change::Update => {
            let entry = json_entry(client, &config)?.ok_or("Missing LotusPulse entry.")?;
            let value = property(&entry, "command")?.ok_or("Missing LotusPulse command.")?;
            let encoded = serde_json::to_string(command)?;
            if client == Client::OpenCode {
                let array = value
                    .array_value()
                    .ok_or("Expected an OpenCode command array.")?;
                let first = array
                    .elements()
                    .into_iter()
                    .next()
                    .ok_or("Missing OpenCode command.")?;
                first
                    .as_string_lit()
                    .ok_or("Expected an OpenCode command string.")?
                    .set_raw_value(encoded);
            } else {
                value
                    .value()
                    .and_then(|v| v.as_string_lit())
                    .ok_or("Expected a command string.")?
                    .set_raw_value(encoded);
            }
            for (key, disabled) in [("enabled", false), ("disabled", true)] {
                if json_flag(&entry, key)? == Some(disabled) {
                    property(&entry, key)?
                        .unwrap()
                        .set_value((!disabled).into());
                }
            }
        }
        Change::Remove => {
            let registry = json_registry(client, &config)?.ok_or("Missing MCP registry.")?;
            property(&registry, NAME)?
                .ok_or("Missing LotusPulse entry.")?
                .remove();
        }
    }
    Ok(config.to_string())
}

fn edit(
    client: Client,
    input: &str,
    exe: &Path,
    change: Change,
    cli: Option<&str>,
) -> Result<String> {
    if client == Client::T3 {
        return Err("Use the T3 Code MCP registry to change this connection.".into());
    }
    let command = exe
        .to_str()
        .ok_or("LotusPulse needs a Unicode installation path.")?;
    let bom = input.starts_with('\u{feff}');
    let text = input.trim_start_matches('\u{feff}');
    let entry = read_registration(client, text)?;
    match (change, entry.as_ref().map(|entry| entry.state(exe))) {
        (Change::Connect, None)
        | (Change::Update, Some(State::Stale))
        | (Change::Remove, Some(State::Stale | State::Current)) => {}
        _ => return Err("The connection changed. Refresh the client row and try again.".into()),
    }
    let mut updated = if client == Client::Codex {
        edit_toml(text, command, change, cli)?
    } else {
        edit_json(client, text, command, change, cli)?
    };
    if bom {
        updated.insert(0, '\u{feff}');
    }
    Ok(updated)
}

fn cli_registration(client: Client, exe: &Path) -> Option<String> {
    // These CLIs accept an isolated user config directory. Stage the registration there
    // because a direct CLI rewrite can change formatting or drop unrelated client settings.
    let cli = client.cli()?;
    let directory = tempfile::tempdir().ok()?;
    let mut command = Command::new(cli);
    let filename = match client {
        Client::Codex => {
            command
                .env("CODEX_HOME", directory.path())
                .args(["mcp", "add", NAME, "--"]);
            "config.toml"
        }
        Client::Claude => {
            command.env("CLAUDE_CONFIG_DIR", directory.path()).args([
                "mcp",
                "add",
                "--scope",
                "user",
                "--transport",
                "stdio",
                NAME,
                "--",
            ]);
            ".claude.json"
        }
        _ => return None,
    };
    probe::run_cli(command.arg(exe)).ok()?;
    let input = fs::read_to_string(directory.path().join(filename)).ok()?;
    let entry = read_registration(client, &input).ok()??;
    entry.command.filter(|command| same_path(command, exe))
}

fn same_input(path: &Path, input: Option<&str>) -> Result<()> {
    if read(path)?.as_deref() != input {
        return Err("Another program changed the configuration. Refresh and retry.".into());
    }
    Ok(())
}

fn replace(path: &Path, before: Option<&str>, after: &str) -> Result<()> {
    let parent = path.parent().ok_or("Missing configuration directory.")?;
    fs::create_dir_all(parent)?;
    let mut stage = tempfile::NamedTempFile::new_in(parent)?;
    if before.is_some() {
        let meta = fs::symlink_metadata(path)?;
        if !meta.file_type().is_file() {
            return Err("Open the client to change a linked configuration file.".into());
        }
        // Windows CopyFile preserves the source file's security attributes.
        fs::copy(path, stage.path())?;
        stage.as_file_mut().set_len(0)?;
    }
    stage.write_all(after.as_bytes())?;
    stage.as_file().sync_all()?;
    same_input(path, before)?;
    if before.is_some() {
        stage.persist(path)?;
    } else {
        stage.persist_noclobber(path)?;
    }
    Ok(())
}

pub fn change(client: Client, exe: &Path, change: Change) -> Result<Row> {
    let path = client
        .path()
        .ok_or("The Windows user profile is unavailable.")?;
    change_at(client, &path, exe, change, true)
}

fn change_at(
    client: Client,
    path: &Path,
    exe: &Path,
    change: Change,
    use_cli: bool,
) -> Result<Row> {
    if client == Client::T3 {
        return Err("Use the T3 Code MCP registry to change this connection.".into());
    }
    let original = read(path)?;
    let input = original
        .as_deref()
        .unwrap_or(if client == Client::Codex { "" } else { "{}\n" });
    let cli = (use_cli && change == Change::Connect)
        .then(|| cli_registration(client, exe))
        .flatten();
    let updated = edit(client, input, exe, change, cli.as_deref())?;
    let registration = read_registration(client, &updated)?;
    if change != Change::Remove {
        let current = registration
            .as_ref()
            .ok_or("No LotusPulse registration after the edit.")?;
        if current.state(exe) != State::Current {
            return Err("The edit did not produce an enabled local connection.".into());
        }
        probe::status(exe, current)?;
    } else if registration.is_some() {
        return Err("The edit did not remove LotusPulse.".into());
    }
    same_input(path, original.as_deref())?;
    if let Some(original) = original.as_deref() {
        let stamp = chrono::Utc::now().format("%Y%m%dT%H%M%S%.9fZ");
        let mut name = path
            .file_name()
            .ok_or("Missing configuration filename.")?
            .to_os_string();
        name.push(format!(".lotuspulse-{stamp}.bak"));
        let backup = path.with_file_name(name);
        fs::copy(path, &backup)?;
        same_input(&backup, Some(original))?;
    }
    replace(path, original.as_deref(), &updated)?;
    let checked = same_input(path, Some(&updated))
        .and_then(|()| inspect(client, path, exe, true, true))
        .and_then(|row| {
            let expected = if change == Change::Remove {
                State::Ready
            } else {
                State::Current
            };
            if row.state == expected {
                Ok(row)
            } else {
                Err("The live connection check failed.".into())
            }
        });
    match checked {
        Ok(mut row) => {
            row.restart = true;
            Ok(row)
        }
        Err(_) => {
            same_input(path, Some(&updated)).map_err(
                |_| "The client changed the file after saving. Review the timestamped backup.",
            )?;
            if let Some(original) = original.as_deref() {
                replace(path, Some(&updated), original)
                    .map_err(|_| "Live check failed and the backup could not be restored. Review the client config.")?;
            } else {
                fs::remove_file(path)?;
            }
            Err("Live connection check failed. The previous configuration was restored.".into())
        }
    }
}

pub fn setup_text(exe: &Path) -> String {
    format!(
        "In T3 Code, open Settings > MCP Servers. Add or edit lotuspulse for this environment.\r\n\
         Transport: stdio\r\nCommand: {}\r\nArguments: none for a new entry. Keep existing arguments and environment when updating.\r\n\
         Save, then reconnect or restart the agent session and call lotus_status.",
        exe.display()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const OLD: &str = r"C:\legacy\lotuspulse-mcp.exe";
    const EXE_PATH: &str = r"C:\Program Files\LotusPulse\lotuspulse-mcp.exe";

    fn fixture(client: Client, registered: bool) -> String {
        if client == Client::Codex {
            let registration = if registered {
                "[mcp_servers.lotuspulse]\ncommand = 'C:\\legacy\\lotuspulse-mcp.exe' # keep explanation\nargs = []\n"
            } else {
                ""
            };
            return format!(
                "# user header\n[mcp_servers.example]\ncommand = 'outside' # other server\n{registration}"
            );
        }
        let registration = if registered {
            match client {
                Client::T3 => {
                    serde_json::json!({"transport":{"type":"stdio","command":OLD,"args":[]}})
                }
                Client::OpenCode => {
                    serde_json::json!({"type":"local","command":[OLD,"--data-directory",r"C:\extra data"],"enabled":true})
                }
                _ => {
                    serde_json::json!({"command":OLD,"args":["--data-directory",r"C:\extra data"],"unknown":"keep"})
                }
            }
        } else {
            serde_json::Value::Null
        };
        let comment = if matches!(client, Client::OpenCode | Client::Cursor | Client::VSCode) {
            "  // user comment\n"
        } else {
            ""
        };
        let lotus = if registered {
            format!(",\n    \"lotuspulse\": {registration}")
        } else {
            String::new()
        };
        format!(
            "{{\r\n{comment}  \"unknown\": [1,2],\n  \"{}\": {{\n    \"example\": {{ \"command\": \"outside\" }}{lotus}\n  }}\n}}\n",
            client.registry()
        )
    }

    #[test]
    fn detects_all_client_states() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("config");
        let exe = Path::new(EXE_PATH);
        for client in Client::ALL {
            assert_eq!(
                inspect(client, &path, exe, false, false).unwrap().state,
                State::Absent
            );
            fs::write(&path, fixture(client, false)).unwrap();
            assert_eq!(
                inspect(client, &path, exe, true, false).unwrap().state,
                State::Ready
            );
            let stale = fixture(client, true);
            fs::write(&path, &stale).unwrap();
            assert_eq!(
                inspect(client, &path, exe, true, false).unwrap().state,
                State::Stale
            );
            let current = if client == Client::T3 {
                stale.replace(&OLD.replace('\\', r"\\"), &EXE_PATH.replace('\\', r"\\"))
            } else {
                edit(client, &stale, exe, Change::Update, None).unwrap()
            };
            fs::write(&path, current).unwrap();
            assert_eq!(
                inspect(client, &path, exe, true, false).unwrap().state,
                State::Current
            );
            fs::write(&path, "{ broken").unwrap();
            assert!(inspect(client, &path, exe, true, false).is_err());
            fs::remove_file(&path).unwrap();
        }
    }

    #[test]
    fn adds_and_removes_only_lotuspulse_in_each_writable_client() {
        let exe = Path::new(EXE_PATH);
        for client in Client::ALL
            .into_iter()
            .filter(|client| *client != Client::T3)
        {
            let before = fixture(client, false);
            let added = edit(client, &before, exe, Change::Connect, None).unwrap();
            let registration = read_registration(client, &added).unwrap().unwrap();
            assert_eq!(registration.command.as_deref(), Some(EXE_PATH));
            assert_eq!(registration.state(exe), State::Current);
            let after = edit(client, &added, exe, Change::Remove, None).unwrap();
            assert!(read_registration(client, &after).unwrap().is_none());
            assert_eq!(after, before, "{}", client.name());
        }
    }

    #[test]
    fn updates_only_the_command_and_preserves_options() {
        let exe = Path::new(EXE_PATH);
        for client in Client::ALL
            .into_iter()
            .filter(|client| *client != Client::T3)
        {
            let before = fixture(client, true);
            let next = edit(client, &before, exe, Change::Update, None).unwrap();
            if client == Client::Codex {
                assert_eq!(next, before.replace(OLD, EXE_PATH));
            } else {
                assert_eq!(
                    next,
                    before.replace(&OLD.replace('\\', r"\\"), &EXE_PATH.replace('\\', r"\\"))
                );
            }
            let original = read_registration(client, &before).unwrap().unwrap();
            let updated = read_registration(client, &next).unwrap().unwrap();
            assert_eq!(original.args, updated.args);
        }
    }

    #[test]
    fn edits_disabled_and_bom_but_leaves_other_flags_and_comments() {
        let exe = Path::new(EXE_PATH);
        let row = r#"{"mcp":{"lotuspulse":{"type":"local","enabled":false,"command":["old"]},"peer":{"enabled":false}}}"#;
        let before = format!("\u{feff}{row}");
        let next = edit(Client::OpenCode, &before, exe, Change::Update, None).unwrap();
        let original = serde_json::to_string(EXE_PATH).unwrap();
        assert_eq!(
            next,
            before
                .replace("\"old\"", &original)
                .replacen("false", "true", 1)
        );
    }

    #[test]
    fn preserves_trailing_comma_and_unrelated_jsonc_comment() {
        let exe = Path::new(EXE_PATH);
        let text = "{\n  \"servers\": {\n    \"lotuspulse\": {\"command\":\"old\"},\n    // unrelated note\n    \"peer\": {\"command\":\"peer\"},\n  },\n}";
        let expected = text.replace("    \"lotuspulse\": {\"command\":\"old\"},\n", "");
        assert_eq!(
            edit(Client::VSCode, text, exe, Change::Remove, None).unwrap(),
            expected
        );
    }

    #[test]
    fn refuses_duplicate_keys_remote_registration_and_t3_edits() {
        let exe = Path::new(EXE_PATH);
        for text in [
            r#"{"mcpServers":{"lotuspulse":{"command":"one"},"lotuspulse":{"command":"two"}}}"#,
            r#"{"mcpServers":{"lotuspulse":{"url":"https://example.invalid"}}}"#,
        ] {
            assert!(edit(Client::Claude, text, exe, Change::Update, None).is_err());
        }
        assert!(edit(Client::T3, "{}", exe, Change::Connect, None).is_err());
    }

    #[test]
    fn atomic_save_detects_a_changed_source_before_overwriting() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("config");
        replace(&path, None, "original bytes").unwrap();
        assert!(replace(&path, Some("earlier bytes"), "update").is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "original bytes");
        replace(&path, Some("original bytes"), "update").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "update");
    }
}
