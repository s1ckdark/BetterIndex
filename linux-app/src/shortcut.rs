use gtk4::gdk;
use std::process::Command;

const MEDIA_KEYS_SCHEMA: &str = "org.gnome.settings-daemon.plugins.media-keys";
const CUSTOM_KEYBINDING_SCHEMA: &str =
    "org.gnome.settings-daemon.plugins.media-keys.custom-keybinding";
const BETTERINDEX_SLOT_PATH: &str =
    "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/betterindex/";

pub const QUICK_PRESETS: [(&str, &str); 4] = [
    ("<Alt>space", "Alt+Space"),
    ("<Control>space", "Ctrl+Space"),
    ("<Control><Alt>space", "Ctrl+Alt+Space"),
    ("<Super>space", "Super+Space"),
];

pub fn format_accelerator_display(accel: &str) -> String {
    let mut parts = Vec::new();
    let mut rest = accel.trim();
    loop {
        if let Some(r) = rest.strip_prefix("<Control>") {
            parts.push("Ctrl".to_string());
            rest = r;
        } else if let Some(r) = rest.strip_prefix("<Primary>") {
            parts.push("Ctrl".to_string());
            rest = r;
        } else if let Some(r) = rest.strip_prefix("<Alt>") {
            parts.push("Alt".to_string());
            rest = r;
        } else if let Some(r) = rest.strip_prefix("<Shift>") {
            parts.push("Shift".to_string());
            rest = r;
        } else if let Some(r) = rest.strip_prefix("<Super>") {
            parts.push("Super".to_string());
            rest = r;
        } else {
            break;
        }
    }

    let key = match rest.to_ascii_lowercase().as_str() {
        "space" => "Space".to_string(),
        "return" => "Enter".to_string(),
        "tab" => "Tab".to_string(),
        "backslash" => "\\".to_string(),
        "slash" => "/".to_string(),
        "grave" => "`".to_string(),
        other if other.len() == 1 => other.to_ascii_uppercase(),
        other if other.starts_with('f') && other[1..].chars().all(|c| c.is_ascii_digit()) => {
            other.to_ascii_uppercase()
        }
        _ => rest.to_string(),
    };
    if !key.is_empty() {
        parts.push(key);
    }
    if parts.is_empty() {
        accel.to_string()
    } else {
        parts.join("+")
    }
}

/// Convert a GTK4 keyval + modifier state into a GNOME/GTK accelerator string (e.g. `<Alt>space`).
/// Returns `None` if only a modifier key was pressed or if neither a modifier nor F1-F12 is present.
pub fn key_event_to_accelerator(keyval: gdk::Key, state: gdk::ModifierType) -> Option<String> {
    // Ignore bare modifier presses
    if matches!(
        keyval,
        gdk::Key::Shift_L
            | gdk::Key::Shift_R
            | gdk::Key::Control_L
            | gdk::Key::Control_R
            | gdk::Key::Alt_L
            | gdk::Key::Alt_R
            | gdk::Key::Super_L
            | gdk::Key::Super_R
            | gdk::Key::Meta_L
            | gdk::Key::Meta_R
            | gdk::Key::Caps_Lock
            | gdk::Key::Num_Lock
    ) {
        return None;
    }

    let is_fn_key = matches!(
        keyval,
        gdk::Key::F1
            | gdk::Key::F2
            | gdk::Key::F3
            | gdk::Key::F4
            | gdk::Key::F5
            | gdk::Key::F6
            | gdk::Key::F7
            | gdk::Key::F8
            | gdk::Key::F9
            | gdk::Key::F10
            | gdk::Key::F11
            | gdk::Key::F12
    );

    let has_ctrl = state.contains(gdk::ModifierType::CONTROL_MASK);
    let has_alt = state.contains(gdk::ModifierType::ALT_MASK);
    let has_super = state.contains(gdk::ModifierType::SUPER_MASK);
    let has_shift = state.contains(gdk::ModifierType::SHIFT_MASK);

    if !is_fn_key && !has_ctrl && !has_alt && !has_super {
        return None;
    }

    let raw_name = keyval.name()?;
    let key_name = raw_name.as_str();

    let mut out = String::new();
    if has_ctrl {
        out.push_str("<Control>");
    }
    if has_alt {
        out.push_str("<Alt>");
    }
    if has_super {
        out.push_str("<Super>");
    }
    if has_shift {
        out.push_str("<Shift>");
    }
    out.push_str(&key_name.to_ascii_lowercase());
    Some(out)
}

/// Register or update BetterIndex's global shortcut in GNOME (`gsettings`) without clobbering
/// any of the user's existing custom keybindings.
/// Returns `Ok(true)` if GNOME keybinding was updated, `Ok(false)` if not on GNOME.
pub fn apply_gnome_shortcut(binding: &str) -> Result<bool, String> {
    let current_out = match Command::new("gsettings")
        .args(["get", MEDIA_KEYS_SCHEMA, "custom-keybindings"])
        .output()
    {
        Ok(o) if o.status.success() => o,
        _ => return Ok(false),
    };

    let current_raw = String::from_utf8_lossy(&current_out.stdout)
        .trim()
        .to_string();
    let mut paths = parse_gvariant_string_list(&current_raw);

    if !paths.iter().any(|p| p == BETTERINDEX_SLOT_PATH) {
        paths.push(BETTERINDEX_SLOT_PATH.to_string());
    }

    let formatted_list = format_gvariant_string_list(&paths);
    run_gsettings(&[
        "set",
        MEDIA_KEYS_SCHEMA,
        "custom-keybindings",
        &formatted_list,
    ])?;

    let app_cmd = resolve_app_toggle_command();
    let schema_with_path = format!("{CUSTOM_KEYBINDING_SCHEMA}:{BETTERINDEX_SLOT_PATH}");
    run_gsettings(&["set", &schema_with_path, "name", "BetterIndex Quick Launcher"])?;
    run_gsettings(&["set", &schema_with_path, "command", &app_cmd])?;
    run_gsettings(&["set", &schema_with_path, "binding", binding])?;

    Ok(true)
}

fn resolve_app_toggle_command() -> String {
    if let Ok(exe) = std::env::current_exe() {
        let s = exe.to_string_lossy().to_string();
        if s.contains(' ') {
            return format!("\"{s}\" --toggle");
        }
        return format!("{s} --toggle");
    }
    "betterindex-app --toggle".to_string()
}

fn run_gsettings(args: &[&str]) -> Result<(), String> {
    let out = Command::new("gsettings")
        .args(args)
        .output()
        .map_err(|e| format!("Failed to invoke gsettings: {e}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    Ok(())
}

pub fn parse_gvariant_string_list(raw: &str) -> Vec<String> {
    let trimmed = raw.trim();
    if trimmed == "@as []" || trimmed == "[]" || trimmed.is_empty() {
        return Vec::new();
    }
    let inner = trimmed
        .trim_start_matches("@as")
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']');
    let mut items = Vec::new();
    for part in inner.split(',') {
        let cleaned = part.trim().trim_matches('\'').trim_matches('"').trim();
        if !cleaned.is_empty() {
            items.push(cleaned.to_string());
        }
    }
    items
}

pub fn format_gvariant_string_list(items: &[String]) -> String {
    if items.is_empty() {
        return "@as []".to_string();
    }
    let quoted: Vec<String> = items
        .iter()
        .map(|s| format!("'{}'", s.replace('\'', "\\'")))
        .collect();
    format!("[{}]", quoted.join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_formats_gvariant_string_lists() {
        assert!(parse_gvariant_string_list("@as []").is_empty());
        let parsed = parse_gvariant_string_list(
            "['/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/custom0/']",
        );
        assert_eq!(parsed.len(), 1);
        let mut all = parsed;
        all.push(BETTERINDEX_SLOT_PATH.to_string());
        let rendered = format_gvariant_string_list(&all);
        assert!(rendered.contains("custom0/"));
        assert!(rendered.contains("betterindex/"));
    }

    #[test]
    fn formats_accelerators_human_readably() {
        assert_eq!(format_accelerator_display("<Alt>space"), "Alt+Space");
        assert_eq!(
            format_accelerator_display("<Control><Alt>space"),
            "Ctrl+Alt+Space"
        );
        assert_eq!(format_accelerator_display("<Super>f"), "Super+F");
    }
}
