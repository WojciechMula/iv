//! User defined commands run on the current image.
//!
//! The list is kept in a TOML file, separately from the rest of the state, so
//! it's easy to edit by hand:
//!
//! ```toml
//! [[plugin]]
//! name = "Edit in GIMP"
//! shortcut = "Ctrl+E"
//! command = "gimp {filename}"
//! wait = false
//! ```

use serde::Deserialize;
use serde::Serialize;
use std::collections::HashSet;
use std::io;
use std::path::Path;
use std::process::Command;
use std::process::Stdio;
use std::sync::mpsc::Sender;

pub const FILE_NAME: &str = "plugins.toml";

/// What the user can put into a command.
pub const PLACEHOLDERS: &str = "{filename} (name of the file, with extension), \
     {filestem} (name without extension), {dir} (current directory)";

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Plugin {
    /// Unique among the plugins.
    pub name: String,
    /// Keys which run the plugin, like "Ctrl+Shift+E" or "F5".
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub shortcut: String,
    /// Run by the shell, in the current directory, with the placeholders replaced.
    pub command: String,
    /// Wait for the command to finish, then reload the file list and the image.
    #[serde(default)]
    pub wait: bool,
}

#[derive(Default, Serialize, Deserialize)]
struct Document {
    #[serde(default)]
    plugin: Vec<Plugin>,
}

/// Reads the plugins; a missing file means there are none.
pub fn load(path: &Path) -> io::Result<Vec<Plugin>> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => return Err(err),
    };
    let document: Document = toml::from_str(&text).map_err(io::Error::other)?;
    Ok(document.plugin)
}

pub fn save(path: &Path, plugins: &[Plugin]) -> io::Result<()> {
    let document = Document {
        plugin: plugins.to_vec(),
    };
    let text = toml::to_string_pretty(&document).map_err(io::Error::other)?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, text)
}

/// Problems which make a list unfit for saving, one per plugin (empty if fine).
pub fn problems(plugins: &[Plugin]) -> Vec<Option<String>> {
    let mut names = HashSet::new();
    let mut shortcuts = HashSet::new();
    plugins
        .iter()
        .map(|plugin| {
            if plugin.name.trim().is_empty() {
                return Some("The name is empty".to_owned());
            }
            if !names.insert(plugin.name.as_str()) {
                return Some("The name is used by another plugin".to_owned());
            }
            if plugin.command.trim().is_empty() {
                return Some("The command is empty".to_owned());
            }
            if !plugin.shortcut.trim().is_empty() {
                let Some(parsed) = parse_shortcut(&plugin.shortcut) else {
                    return Some("Unknown shortcut, try for example Ctrl+Shift+E".to_owned());
                };
                if !shortcuts.insert((parsed.0, parsed.1)) {
                    return Some("The shortcut is used by another plugin".to_owned());
                }
            }
            None
        })
        .collect()
}

/// Parses "Ctrl+Shift+E" and the like. Modifiers are case insensitive.
pub fn parse_shortcut(text: &str) -> Option<(egui::Modifiers, egui::Key)> {
    let mut modifiers = egui::Modifiers::NONE;
    let mut parts: Vec<&str> = text.split('+').map(str::trim).collect();
    let key = egui::Key::from_name(parts.pop()?)?;
    for part in parts {
        match part.to_ascii_lowercase().as_str() {
            "ctrl" | "control" | "cmd" => modifiers.command = true,
            "shift" => modifiers.shift = true,
            "alt" => modifiers.alt = true,
            _ => return None,
        }
    }
    if modifiers.command {
        modifiers.ctrl = true;
    }
    Some((modifiers, key))
}

/// Replaces the placeholders with the quoted values, so that the shell sees each
/// of them as a single word.
pub fn expand(command: &str, file: &Path, dir: &Path) -> String {
    let name = file.file_name().unwrap_or_default().to_string_lossy();
    let stem = file.file_stem().unwrap_or_default().to_string_lossy();
    let dir = dir.to_string_lossy();

    let mut result = String::new();
    let mut rest = command;
    while let Some(start) = rest.find('{') {
        result.push_str(&rest[..start]);
        rest = &rest[start..];
        let value = [
            ("{filename}", &name),
            ("{filestem}", &stem),
            ("{dir}", &dir),
        ]
        .into_iter()
        .find(|(placeholder, _)| rest.starts_with(placeholder));
        match value {
            Some((placeholder, value)) => {
                result.push_str(&quote(value));
                rest = &rest[placeholder.len()..];
            }
            None => {
                result.push('{');
                rest = &rest[1..];
            }
        }
    }
    result.push_str(rest);
    result
}

fn quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', r"'\''"))
}

/// Result of a command whose end the application waits for.
pub struct Finished {
    pub name: String,
}

/// Runs the command in the background. Errors are logged. If `done` is given,
/// it gets a message after the command ends, successfully or not.
pub fn run(
    plugin: &Plugin,
    file: &Path,
    dir: &Path,
    done: Option<(Sender<Finished>, egui::Context)>,
) {
    let command = expand(&plugin.command, file, dir);
    let name = plugin.name.clone();
    let dir = dir.to_owned();
    log::info!("Plugin '{name}': {command}");

    let spawned = Command::new("sh")
        .arg("-c")
        .arg(&command)
        .current_dir(&dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn();
    let child = match spawned {
        Ok(child) => child,
        Err(err) => {
            log::error!("Plugin '{name}': can't run '{command}': {err}");
            return;
        }
    };

    std::thread::spawn(move || {
        match child.wait_with_output() {
            Ok(output) if output.status.success() => (),
            Ok(output) => log::error!(
                "Plugin '{name}' failed with {}: {}",
                output.status,
                String::from_utf8_lossy(&output.stderr).trim()
            ),
            Err(err) => log::error!("Plugin '{name}': can't wait for the command: {err}"),
        }
        if let Some((sender, ctx)) = done {
            let _ = sender.send(Finished { name });
            ctx.request_repaint();
        }
    });
}

#[cfg(test)]
mod test {
    use super::*;

    #[test]
    fn placeholders() {
        let file = Path::new("/pics/it's a.jpg");
        let dir = Path::new("/pics");
        assert_eq!(
            expand("cp {filename} {dir}/{filestem}.bak {other} {", file, dir),
            r"cp 'it'\''s a.jpg' '/pics'/'it'\''s a'.bak {other} {"
        );
    }

    #[test]
    fn shortcuts() {
        let (modifiers, key) = parse_shortcut("ctrl + Shift+E").unwrap();
        assert!(modifiers.command && modifiers.shift && !modifiers.alt);
        assert_eq!(key, egui::Key::E);
        assert_eq!(parse_shortcut("F5").unwrap().0, egui::Modifiers::NONE);
        assert!(parse_shortcut("Hyper+E").is_none());
        assert!(parse_shortcut("Ctrl+").is_none());
    }

    #[test]
    fn list_problems() {
        let plugin = |name: &str, shortcut: &str| Plugin {
            name: name.to_owned(),
            shortcut: shortcut.to_owned(),
            command: "true".to_owned(),
            wait: false,
        };
        let list = [
            plugin("a", "F5"),
            plugin("a", ""),
            plugin("b", "F5"),
            plugin("c", "Nope"),
            plugin("", ""),
            plugin("d", ""),
        ];
        let found: Vec<bool> = problems(&list).iter().map(Option::is_some).collect();
        assert_eq!(found, [false, true, true, true, true, false]);
    }

    #[test]
    fn file_round_trip() {
        let dir = std::env::temp_dir().join(format!("iv-plugins-{}", std::process::id()));
        let path = dir.join(FILE_NAME);
        assert!(load(&path).unwrap().is_empty());
        let list = vec![Plugin {
            name: "x".to_owned(),
            shortcut: "Ctrl+E".to_owned(),
            command: "echo {filename}".to_owned(),
            wait: true,
        }];
        save(&path, &list).unwrap();
        assert_eq!(load(&path).unwrap(), list);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
