//! The one file the panel writes: per-jail `ignoreip` overrides.

use super::JailName;

/// Read after `jail.conf`, `jail.local` and `jail.d/*.conf`, so it wins without editing them.
pub const JAIL_OVERRIDE_PATH: &str = "/etc/fail2ban/jail.d/zz-openoxide.local";

/// Whether an entry fail2ban reports can be written back: an address, block or host name.
pub fn is_ignore_entry(entry: &str) -> bool {
    !entry.is_empty()
        && entry
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | ':' | '/' | '-' | '_'))
}

/// Each jail gets its whole list, because `%(known/ignoreip)s` recurses on real releases.
/// `None` when an entry could not be written back faithfully.
pub fn jail_override(jails: &[(JailName, Vec<String>)]) -> Option<String> {
    let mut file = String::from(
        "# Written by OpenOxide: addresses these jails must never ban.\n\
         # It overrides `ignoreip` set elsewhere for these jails; edit or delete it to change that.\n",
    );
    for (jail, entries) in jails {
        if !entries.iter().all(|entry| is_ignore_entry(entry)) {
            return None;
        }
        file.push_str(&format!("\n[{jail}]\nignoreip = {}\n", entries.join(" ")));
    }
    Some(file)
}
