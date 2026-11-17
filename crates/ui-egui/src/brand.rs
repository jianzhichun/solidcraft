//! A build that carries SolidCraft inside another product: the host names it once at start
//! (`solidcraft_ui_text::set_product_name`), the messages say that name, and SolidCraft's own ways
//! out are not offered there — its issue tracker (Report an Issue…, Create Issue…, a crash's
//! report), its documentation and release pages, its community links, its update check and its
//! command-line install. They are the product's to offer. Nothing changes while no host names one.

/// A host carries SolidCraft under another product's name.
pub fn hosted() -> bool {
    solidcraft_ui_text::product_name() != solidcraft_ui_text::PRODUCT_NAME
}

/// SolidCraft's own issue tracker (a GitHub draft or its ticket server) is offered.
pub fn own_report_flow() -> bool {
    !hosted()
}

/// A Help item that leads to SolidCraft itself (its pages, tracker, updates, command-line tools)
/// rather than to this window's own content. `id`: a Help item or a link's id.
pub fn leads_to_solidcraft(id: &str) -> bool {
    matches!(id, "docs" | "version" | "updates" | "report" | "crashes" | "connect" | "install_cli") || crate::links::by_id(id).is_some()
}

/// A command for SolidCraft's own issue tracker or crash reports (Report an Issue, its status,
/// Crash Reports): command search does not offer it under a host's name.
pub fn hides_command(id: &str) -> bool {
    hosted() && (id.starts_with("diagnostics.report_issue") || id.starts_with("diagnostics.crash_report"))
}

#[cfg(test)]
mod tests {
    /// Unnamed, the build is SolidCraft's own and offers everything (the name is process-wide, so
    /// the hosted case is tested where the host names it: the render server).
    #[test]
    fn unnamed_offers_solidcraft_s_own_ways_out() {
        assert!(!super::hosted());
        assert!(super::own_report_flow());
        assert!(super::leads_to_solidcraft("report") && super::leads_to_solidcraft("kofi") && !super::leads_to_solidcraft("about"));
        assert!(!super::hides_command("diagnostics.report_issue"));
    }
}
