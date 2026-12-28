//! Whether files dragged onto the island are for the phone (`shelf/drop.rs` asks).

use std::sync::atomic::{AtomicBool, Ordering};

/// There is the tab, and a phone has come.
static TAB: AtomicBool = AtomicBool::new(false);
static PHONE: AtomicBool = AtomicBool::new(false);

pub fn set_tab(on: bool) {
    TAB.store(on, Ordering::Relaxed);
}

pub fn set_phone(on: bool) {
    PHONE.store(on, Ordering::Relaxed);
}

/// `others`: another tab would take them.
fn takes(tab: bool, phone: bool, others: bool) -> bool {
    tab && (phone || !others)
}

pub fn is_for_phone(others: bool) -> bool {
    takes(TAB.load(Ordering::Relaxed), PHONE.load(Ordering::Relaxed), others)
}

#[cfg(test)]
mod tests {
    use super::takes;

    #[test]
    fn a_phone_that_is_there_goes_before_the_shelf() {
        assert!(takes(true, true, true) && takes(true, false, false));
        assert!(!takes(true, false, true), "nobody to give them to: the shelf as always");
        assert!(!takes(false, true, false));
    }
}
