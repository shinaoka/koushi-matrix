//! Copy accounting for one SDK batch (#2701).

#[cfg(test)]
thread_local! {
    static COPIED_ROWS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Canonical rows the batch path copied on this thread since the last call.
#[cfg(test)]
pub(super) fn take_copied_rows() -> usize {
    COPIED_ROWS.replace(0)
}

#[cfg(test)]
pub(super) fn record_copied_rows(rows: usize) {
    COPIED_ROWS.set(COPIED_ROWS.get() + rows);
}
