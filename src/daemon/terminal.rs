use crate::session::LABEL_KITTY_SESSION;
use serde_json::{Value, json};

/// Parameters shared by the framed daemon and the one-shot launch-pane connection.
pub struct TerminalRun<'a> {
    pub machine: Option<&'a str>,
    pub session: &'a str,
    pub cwd: Option<&'a str>,
    pub argv: &'a [String],
    pub size: Option<(u16, u16)>,
    pub keep: bool,
    pub rm: bool,
}

impl<'a> TerminalRun<'a> {
    pub fn shell(machine: Option<&'a str>, session: &'a str, cwd: Option<&'a str>) -> Self {
        Self {
            machine,
            session,
            cwd,
            argv: &[],
            size: None,
            keep: true,
            rm: true,
        }
    }

    pub fn params(&self) -> Value {
        let labels = if self.session.is_empty() {
            json!({})
        } else {
            json!({ LABEL_KITTY_SESSION: self.session })
        };
        let size = self
            .size
            .filter(|&(cols, rows)| cols > 0 && rows > 0)
            .map(|(cols, rows)| json!({ "cols": cols, "rows": rows }));
        json!({
            "no_parent": true,
            "keep": self.keep,
            "rm": self.rm,
            "on": self.machine,
            "argv": self.argv,
            "line": null,
            "cwd": self.cwd,
            "env": {},
            "labels": labels,
            "size": size,
        })
    }
}

pub fn session_label_params(terminal: &str, name: &str) -> Value {
    json!({"terminal": terminal, "labels": { LABEL_KITTY_SESSION: name }})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_defaults_and_custom_command_options() {
        let shell = TerminalRun::shell(None, "dev", Some("/work"));
        assert_eq!(
            shell.params(),
            json!({
                "no_parent": true, "keep": true, "rm": true, "on": null,
                "argv": [], "line": null, "cwd": "/work", "env": {},
                "labels": {"kitty_session": "dev"}, "size": null,
            })
        );
        let cmd = TerminalRun {
            argv: &["make".into()],
            keep: false,
            rm: false,
            size: Some((80, 0)),
            ..TerminalRun::shell(Some("vps"), "", None)
        };
        let params = cmd.params();
        assert_eq!(params["labels"], json!({}));
        assert_eq!(params["size"], Value::Null);
        assert_eq!(params["on"], "vps");
        assert_eq!(params["argv"], json!(["make"]));
        assert_eq!(params["keep"], false);
        assert_eq!(params["rm"], false);
    }
}
