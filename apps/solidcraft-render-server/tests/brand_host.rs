#![allow(clippy::print_stderr)] // these are the same host-behavior assertions ui-egui's brand:: tests keep; they print on failure only

//! The host's brand hooks on the UI's own harness: a refused command is refused whichever way it
//! comes, has no key and command search does not offer it; a quiet refusal stays off the status
//! line. Moved here from `crates/ui-egui/src/brand.rs`'s unit tests: that crate's `--lib` test
//! target needs more memory than the build host's 12G scope (12-06), and this crate already links
//! the same code (its brand_scan walks the whole UI with the same hooks). The unnamed-build case
//! stays in ui-egui, where the process has no product name.

use solidcraft_ui_egui::scenario::Harness;
use solidcraft_ui_egui::{agent_chat, brand, keymap, shortcut_box};

#[test]
fn a_quiet_command_s_refusal_stays_off_the_status_line() {
    let mut h = Harness::new();
    h.app.start("drawing.export");
    assert!(h.app.status.as_ref().is_some_and(|s| s.2), "unquiet: the reason is shown");
    h.app.status = None;
    brand::quiet_commands(&["drawing.export"]);
    h.app.start("drawing.export");
    assert!(h.app.status.is_none(), "quiet: nothing on the status line");
    brand::quiet_commands(&[]);
}

#[test]
fn a_refused_assistant_is_refused_and_not_offered() {
    let mut h = Harness::new();
    let offered = |app: &solidcraft_ui_egui::SolveApp| shortcut_box::search(app, "assistant").iter().any(|row| row.0 == "ui.assistant");
    assert!(offered(&h.app) && agent_chat::shown(&h.app));
    brand::refuse_commands(&[("ui.assistant", "这里不提供助手")]);
    assert!(!offered(&h.app) && !agent_chat::shown(&h.app));
    assert!(keymap::keys(&h.app, "ui.assistant").is_empty(), "no key runs it");
    let run = h.app.run("ui.assistant", serde_json::json!({})).unwrap_err();
    assert!(run.contains("这里不提供助手"), "{run}");
    h.app.start("ui.assistant");
    assert!(!h.app.agent_chat.open);
    let ctx = h.ctx.clone();
    let control = agent_chat::control(&mut h.app, &ctx, &serde_json::json!({"connect": true})).unwrap_err();
    assert!(control.contains("这里不提供助手"), "{control}");
    brand::refuse_commands(&[]);
    assert!(offered(&h.app));
}
