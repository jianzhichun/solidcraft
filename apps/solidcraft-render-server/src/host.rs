//! The host's editor, not SolidCraft's app: the product's name in every message, SolidCraft's own
//! ways out refused (its problem reports, its Assistant), and the UI in `embed_editor` mode (no
//! application bar, start page or file commands of its own). The binary applies it; the brand
//! scan (`tests/brand_scan.rs`) applies the same and walks what a user can reach.

use solidcraft_ui_egui::SolveApp;

/// The product this editor is part of: the UI's messages name it where they name SolidCraft, and
/// SolidCraft's own report, update and community entries are left out
/// (`solidcraft_ui_egui::brand`).
pub const PRODUCT: &str = "SolidZ";

/// Why `diagnostics.report_issue` refuses here (shown as "<command>当前不可用：<this>").
pub const REPORTS_REFUSED: &str = "这里不能发送问题报告";

/// Why upstream's Assistant is refused here (shown as "<command>当前不可用：<this>"): the host's chat
/// is the assistant, and an agent started from this UI would write and export around the host
/// (no `ask_save`, so no trial mark or read-only check).
pub const ASSISTANT_REFUSED: &str = "这里不提供助手，请用对话里的助手";

/// Process-wide, before any message is read: the product's name, and SolidCraft's own problem
/// reports (system info, the log, a screenshot to its ticket site) never leave from here, whoever
/// asks: the user's UI or the model over the control channel.
pub fn name_product() {
    solidcraft_ui_text::set_product_name(PRODUCT);
    solidcraft_engine::io::set_mesh_producer(PRODUCT);
    solidcraft_engine::report_issue::refuse(Some(REPORTS_REFUSED));
}

/// Why EasyPrint is refused here: the file would go from this editor to an outside website, around
/// the host's exports (no `ask_save`, so no trial mark or read-only check).
pub const OUTSIDE_SERVICE_REFUSED: &str = "这里不发送到外部服务，请导出后自己上传";
/// 0.46's app bar (Assistant, Help, Report a bug, Donate, Discord tiles) is not drawn in an embedded editor; its customise and
/// reset commands would open that bar's tile picker all the same, so the host refuses them.
pub const APP_BAR_REFUSED: &str = "这个编辑界面没有应用栏";

/// On the UI's thread, before its app is made: no Assistant panel, key, search row or agent
/// process, and no upload to an outside service (EasyPrint).
pub fn refuse_on_this_thread() {
    solidcraft_ui_egui::brand::refuse_commands(&[
        ("ui.assistant", ASSISTANT_REFUSED),
        ("file.open_in_easyprint", OUTSIDE_SERVICE_REFUSED),
        ("ui.appBarCustomize", APP_BAR_REFUSED),
        ("ui.appBarReset", APP_BAR_REFUSED),
    ]);
    // the plugin reads the design's rebuild script after the assistant's calls; a design it cannot be written for (bodies moved
    // between components) refuses it, and the plugin reads that from the answer: not a message for the user
    solidcraft_ui_egui::brand::quiet_commands(&["timeline.export_script"]);
}

/// The app as the host's editor (#8517: no app bar, start page, New/Open/Save/Close; ribbon,
/// browser, timeline and properties stay).
pub fn editor(app: &mut SolveApp) {
    app.embed_editor = true;
}

/// The host's look on the editor, at start (`--theme`, `--lang`) and whenever the host switches
/// (`look`): its light or dark theme and its language. Upstream reads both on every pass, so the
/// next one draws in them: a pass's text is in `preferences.language` (`SolveApp::prepare_text`,
/// which also sets the fonts up again for a new one), and `apply_look` restyles once `ui.dark`
/// changes. The theme is set as Settings › Theme sets one (`prefs::select_theme`): the preference
/// and `ui.dark` together -- the preference alone restyles nothing.
pub fn look(app: &mut SolveApp, dark: bool, lang: &str) {
    app.preferences.language = language(lang).to_owned();
    app.preferences.theme = if dark { "dark" } else { "light" }.to_owned();
    app.ui.dark = dark;
}

/// The UI's catalogue for a host's language tag (`zh-CN`, `en-US`, `zh`), read as upstream reads
/// the system's (`match_system_tags`: the exact catalogue, then the base language, Chinese by script
/// or region; English for anything else). The catalogues must be installed (`SolveApp::new` does).
pub fn language(tag: &str) -> &'static str {
    solidcraft_ui_text::match_system_tags(&[tag.to_owned()])
}

#[cfg(test)]
mod tests {
    use super::*;
    use solidcraft_ui_egui::scenario::Harness;

    /// Every text the last frame painted and every accessible label (as the brand scan reads them).
    fn shown(h: &Harness) -> Vec<String> {
        fn painted(shape: &egui::Shape, out: &mut Vec<String>) {
            match shape {
                egui::Shape::Text(t) => out.push(t.galley.text().to_string()),
                egui::Shape::Vec(v) => v.iter().for_each(|s| painted(s, out)),
                _ => {}
            }
        }
        let mut out = Vec::new();
        h.shapes.iter().for_each(|s| painted(&s.shape, &mut out));
        if let Some(tree) = h.output.accesskit_update.as_ref() {
            for (_, n) in &tree.nodes {
                out.extend([n.label(), n.value()].into_iter().flatten().map(str::to_string));
            }
        }
        out.retain(|t| !t.trim().is_empty());
        out
    }

    fn chinese(texts: &[String]) -> Vec<&String> {
        texts.iter().filter(|t| t.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c))).collect()
    }

    fn dark(h: &Harness) -> bool {
        h.ctx.global_style().visuals.dark_mode
    }

    #[test]
    fn host_tags_read_as_the_ui_catalogues() {
        solidcraft_ui_egui::i18n::install();
        let read: Vec<&str> = ["zh-CN", "zh", "zh-Hant-TW", "en-US", "en", "de-AT", "", "xx"].into_iter().map(language).collect();
        assert_eq!(read, ["zh", "zh", "zh-TW", "en", "en", "de", "en", "en"]);
    }

    /// The host switches while the editor runs: the following frames are in its language and theme,
    /// both ways, with no restart.
    #[test]
    fn the_editor_follows_the_host_look_while_it_runs() {
        let mut h = Harness::new();
        editor(&mut h.app);
        // what the render server did at start before `look`: the theme preference alone leaves the UI dark
        h.app.preferences.theme = "light".into();
        h.frames(2);
        assert!(dark(&h), "upstream now restyles from the preference alone: `look` need not set ui.dark");

        look(&mut h.app, false, "zh-CN");
        h.frames(3);
        let zh = shown(&h);
        assert_eq!((h.app.preferences.language.as_str(), dark(&h)), ("zh", false));
        assert!(chinese(&zh).len() >= 5, "zh-CN: little Chinese shown: {zh:?}");

        look(&mut h.app, true, "en");
        h.frames(3);
        let en = shown(&h);
        assert_eq!((h.app.preferences.language.as_str(), dark(&h)), ("en", true));
        assert!(chinese(&en).is_empty(), "en: Chinese still shown: {:?}", chinese(&en));
        assert!(en.len() >= 5, "en: little text shown: {en:?}");

        look(&mut h.app, false, "zh-CN");
        h.frames(3);
        let again = shown(&h);
        assert!(!dark(&h) && chinese(&again).len() >= 5, "back to zh-CN: {again:?}");
    }
}
