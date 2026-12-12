pub const LABEL_KITTY_SESSION: &str = "kitty_session";

const ADJECTIVES: [&str; 16] = [
    "amber", "brisk", "calm", "cedar", "clear", "coral", "crisp", "dawn", "ember", "frost",
    "ivory", "lunar", "misty", "olive", "quiet", "swift",
];
const NOUNS: [&str; 16] = [
    "brook", "cliff", "cloud", "crane", "finch", "fjord", "fox", "grove", "hawk", "maple", "otter",
    "peak", "pine", "reef", "river", "stone",
];

/// Format `(Some("machine"), "name")` as `"machine:name"` or `(None, "name")` as `"name"`.
pub fn display_session(machine: Option<&str>, name: &str) -> String {
    match machine {
        Some(m) if !m.is_empty() => format!("{m}:{name}"),
        _ => name.to_owned(),
    }
}

pub fn validate_session_name(raw: &str) -> Result<String, String> {
    let name = raw.trim();
    if name.is_empty() || name.contains([':', '\n', '\r']) {
        return Err(format!(
            "Invalid session name {raw:?}: cannot be empty or contain ':'."
        ));
    }
    Ok(name.to_owned())
}

/// Split `"machine:name"` into `(Some("machine"), "name")` or `(None, "name")`.
pub fn split_session_display(session: &str) -> (Option<&str>, &str) {
    if let Some((machine, name)) = session.split_once(':') {
        let m = if machine.is_empty() {
            None
        } else {
            Some(machine)
        };
        (m, name)
    } else {
        (None, session)
    }
}

fn random_session_name() -> String {
    let adj = ADJECTIVES[fastrand::usize(..ADJECTIVES.len())];
    let noun = NOUNS[fastrand::usize(..NOUNS.len())];
    format!("{adj}-{noun}")
}

pub fn unused_session_name(is_taken: impl Fn(&str) -> bool) -> String {
    for _ in 0..32 {
        let candidate = random_session_name();
        if !is_taken(&candidate) {
            return candidate;
        }
    }
    format!("{}-{:04x}", random_session_name(), fastrand::u16(..))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_display_round_trips_local_and_remote_names() {
        for machine in [None, Some("vps")] {
            let display = display_session(machine, "dev");
            assert_eq!(split_session_display(&display), (machine, "dev"));
        }
        assert_eq!(split_session_display(":dev"), (None, "dev"));
        assert_eq!(validate_session_name(" dev ").unwrap(), "dev");
        for invalid in ["", "  ", "vps:dev", "a\nb", "a\rb"] {
            assert!(validate_session_name(invalid).is_err());
        }
    }
}
