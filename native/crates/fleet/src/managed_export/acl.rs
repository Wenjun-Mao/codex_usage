//! A managed NTFS ledger has one protected Owner Rights ACE. Auto-inherited
//! flags vary between newly created sidecars and collector-secured copies.
pub(super) fn private_dacl(sddl: &str, directory: bool, sidecar: bool) -> bool {
    if directory {
        return matches!(sddl, "D:P(A;OICI;FA;;;OW)" | "D:PAI(A;OICI;FA;;;OW)");
    }
    matches!(sddl, "D:P(A;;FA;;;OW)" | "D:PAI(A;;FA;;;OW)")
        || sidecar && matches!(sddl, "D:AI(A;ID;FA;;;OW)" | "D:(A;ID;FA;;;OW)")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_sidecars_can_inherit_from_the_checked_directory() {
        for dacl in ["D:P(A;OICI;FA;;;OW)", "D:PAI(A;OICI;FA;;;OW)"] {
            assert!(private_dacl(dacl, true, false));
            assert!(!private_dacl(dacl, false, false));
        }
        for dacl in ["D:P(A;;FA;;;OW)", "D:PAI(A;;FA;;;OW)"] {
            assert!(private_dacl(dacl, false, false));
            assert!(private_dacl(dacl, false, true));
            assert!(!private_dacl(dacl, true, false));
        }
        let inherited = "D:AI(A;ID;FA;;;OW)";
        assert!(private_dacl(inherited, false, true));
        assert!(!private_dacl(inherited, false, false));
        for dacl in [
            "",
            "D:(A;;FA;;;OW)",
            "D:PAI(A;;FA;;;WD)",
            "D:PAI(A;;FA;;;OW)(A;;FR;;;BU)",
            "D:AI(A;ID;FA;;;OW)(A;ID;FR;;;WD)",
        ] {
            assert!(!private_dacl(dacl, false, false));
            assert!(!private_dacl(dacl, false, true));
            assert!(!private_dacl(dacl, true, false));
        }
    }
}
