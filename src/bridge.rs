//! Answers read-only questions about the desktop for bd-bridge.
//!
//! This is separate from the shell's control channel and shares no credential
//! with it. Nothing here can change the desktop, and window titles and
//! identifiers are never given out.
use crate::server::Server;
use bd_bridge::{
    provider::Link,
    wire::{Code, Fault},
};
use serde_json::{Value, json};

pub(crate) struct Bridge(Option<Link>);

impl Bridge {
    /// Does nothing unless `bd-bridge session` started this compositor.
    pub(crate) fn new() -> Self {
        Self(Link::from_environment(
            "compositor",
            &["desktop.health", "desktop.layout"],
        ))
    }

    pub(crate) fn pump(&mut self, server: &Server, shell: &str, restarts: u32) {
        if let Some(link) = &mut self.0
            && !link.pump(|question, _| answer(server, shell, restarts, question))
        {
            self.0 = None;
        }
    }
}

fn answer(server: &Server, shell: &str, restarts: u32, question: &str) -> Result<Value, Fault> {
    match question {
        "desktop.health" => Ok(json!({
            "shell": if server.launch_config.has_shell() { shell } else { "none" },
            "shell_restarts": restarts,
            "locked": server.lock.active(),
            "logging_out": server.logout_pending,
        })),
        "desktop.layout" if server.lock.active() => {
            Err(Fault::new(Code::Locked, "The screen is locked"))
        }
        "desktop.layout" => Ok(layout(server)),
        _ => Err(Fault::new(Code::Invalid, "Unknown question")),
    }
}

fn layout(server: &Server) -> Value {
    let now = crate::control::snapshot(server);
    let windows: Vec<_> = now
        .windows
        .iter()
        .map(|window| {
            json!({
                "app": app(server, &window.id),
                "workspace": window.workspace + 1,
                "active": window.active,
                "minimized": window.minimized,
                "tiled": window.tiled,
                "placement": window.placement,
                "place": window.geometry,
            })
        })
        .collect();
    json!({
        "screens": now.outputs,
        "work_area": now.work_area,
        "panels": now.panel_rects,
        "workspace": now.workspace + 1,
        "tiled_workspaces": now.tiling,
        "fullscreen": now.fullscreen_active,
        "windows": windows,
    })
}

/// The application's own name for itself, kept to what such names look like.
fn app(server: &Server, id: &str) -> String {
    server
        .windows
        .iter()
        .filter_map(|entry| entry.handle.as_ref())
        .find(|handle| handle.identifier() == id)
        .map(|handle| handle.app_id())
        .filter(|app| app.len() <= 128)
        .unwrap_or_default()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || "._-".contains(*c))
        .collect()
}

#[cfg(test)]
pub(crate) fn verify_locked(server: &Server) {
    let ask = |question| answer(server, "running", 0, question);
    assert_eq!(ask("desktop.layout").unwrap_err().code, Code::Locked);
    assert_eq!(ask("desktop.health").unwrap()["locked"], true);
}

#[test]
fn health_is_told_and_unknown_questions_are_not_answered() {
    let (_, server) = Server::new(800, 600).unwrap();
    let ask = |question| answer(&server, "running", 2, question);
    assert_eq!(
        ask("desktop.health").unwrap(),
        json!({"shell": "none", "shell_restarts": 2, "locked": false, "logging_out": false})
    );
    let layout = ask("desktop.layout").unwrap();
    assert_eq!(
        (&layout["workspace"], &layout["windows"]),
        (&json!(1), &json!([]))
    );
    assert_eq!(layout["screens"][0]["width"], 800);
    assert_eq!(ask("desktop.lock").unwrap_err().code, Code::Invalid);
}
