//! Read-only mode: an embedding host (SolidZ, when its license has expired) lets the design be opened and looked at, and
//! refuses every change to it with a reason. Held per process, not per `Session`: new/open/recover replace the Session.
//!
//! The rule is on the outcome, not on a list of commands: a command that left the design (or what is hidden) different is
//! undone and refused, so a command added later is covered; only what writes a file of the design without changing it
//! (`file.save`, `file.save_as`) and what puts back an older state (`edit.undo`/`edit.redo`) is named. Opening a design
//! (`doc.open`), looking, selecting, measuring and exporting stay.

use std::cell::RefCell;

thread_local! {
    static REASON: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// Commands that do not change the design in memory but write it, or replay history over it.
const REFUSED: &[&str] = &["file.save", "file.save_as", "edit.undo", "edit.redo", "edit.repeat", "doc.recover"];

/// Commands that replace the design by another one the user chose: reading, not changing.
const OPENS: &[&str] = &["doc.open"];

/// Turns read-only on with the reason shown to the user and the model, or off (`None`, or nothing but spaces).
pub fn set(reason: Option<String>) {
    let reason = reason.map(|r| r.trim().chars().take(200).collect::<String>()).filter(|r| !r.is_empty());
    REASON.with(|cell| *cell.borrow_mut() = reason);
}

/// The reason, while read-only is on.
pub fn reason() -> Option<String> {
    REASON.with(|cell| cell.borrow().clone())
}

/// Why `command` may not run at all now, before it does.
pub fn refusal(command: &str) -> Option<String> {
    reason().filter(|_| REFUSED.contains(&command))
}

/// Why a command that ran and changed the design must be undone, after it ran.
pub fn change_refusal(command: &str) -> Option<String> {
    reason().filter(|_| !OPENS.contains(&command))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_by_default_and_blank_turns_it_off() {
        set(None);
        assert!(refusal("file.save").is_none() && change_refusal("solid.box").is_none());
        set(Some("  ".into()));
        assert!(reason().is_none());
    }

    #[test]
    fn on_refuses_saving_and_changes_but_not_opening() {
        set(Some("授权已到期".into()));
        assert_eq!(refusal("file.save").as_deref(), Some("授权已到期"));
        assert!(refusal("view.fit").is_none());
        assert!(change_refusal("solid.box").is_some());
        assert!(change_refusal("doc.open").is_none());
        set(None);
    }
}
