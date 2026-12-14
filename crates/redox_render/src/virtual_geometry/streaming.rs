//! Pure load planning for streamed VG pages (VG-03 step 4, spec F3-01 step 2).
//!
//! The GPU traversal emits per-page request streaks; the CPU turns them into a
//! bounded load list. Priority: request streak (consecutive frames needed)
//! first, then DAG level (deeper pages are closer to the camera), then page id.
//! Resident, in-flight and known-bad pages are skipped; the byte budget always
//! allows at least one page (mirrors the texture streamer rule).

/// One page the traversal wanted this frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LoadCandidate {
    /// Global page id.
    pub page: u32,
    /// Consecutive frames this page has been requested.
    pub streak: u32,
    /// DAG level of the requesting cluster (higher = deeper = more urgent).
    pub level: u32,
    /// Encoded size of the page in bytes (page-table length).
    pub bytes: u64,
}

/// Chooses which pages to load now, in priority order.
///
/// Duplicates keep the highest-priority occurrence. At most `budget_bytes`
/// worth of pages are returned, except the single highest-priority page is
/// always returned when any candidate passes the filters.
pub fn plan_loads(
    candidates: &[LoadCandidate],
    is_resident: impl Fn(u32) -> bool,
    is_inflight: impl Fn(u32) -> bool,
    is_bad: impl Fn(u32) -> bool,
    budget_bytes: u64,
) -> Vec<u32> {
    let mut filtered: Vec<&LoadCandidate> = candidates
        .iter()
        .filter(|c| !is_resident(c.page) && !is_inflight(c.page) && !is_bad(c.page))
        .collect();
    filtered.sort_by(|a, b| {
        b.streak
            .cmp(&a.streak)
            .then(b.level.cmp(&a.level))
            .then(a.page.cmp(&b.page))
    });
    let mut out = Vec::new();
    let mut spent: u64 = 0;
    let mut seen = std::collections::HashSet::new();
    for cand in filtered {
        if !seen.insert(cand.page) {
            continue;
        }
        if !out.is_empty() && spent.saturating_add(cand.bytes) > budget_bytes {
            continue;
        }
        spent = spent.saturating_add(cand.bytes);
        out.push(cand.page);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cand(page: u32, streak: u32, level: u32, bytes: u64) -> LoadCandidate {
        LoadCandidate {
            page,
            streak,
            level,
            bytes,
        }
    }

    #[test]
    fn priority_is_streak_then_level_then_page() {
        let cands = vec![
            cand(5, 1, 9, 10),
            cand(2, 3, 1, 10),
            cand(9, 3, 4, 10),
            cand(1, 3, 4, 10),
        ];
        let got = plan_loads(&cands, |_| false, |_| false, |_| false, 1_000);
        assert_eq!(got, vec![1, 9, 2, 5]);
    }

    #[test]
    fn budget_allows_at_least_one_page() {
        let cands = vec![cand(1, 5, 1, 100), cand(2, 4, 1, 100), cand(3, 3, 1, 100)];
        let got = plan_loads(&cands, |_| false, |_| false, |_| false, 150);
        assert_eq!(got, vec![1]);
        let got = plan_loads(&cands, |_| false, |_| false, |_| false, 250);
        assert_eq!(got, vec![1, 2]);
    }

    #[test]
    fn resident_inflight_and_bad_are_skipped_and_duplicates_collapse() {
        let cands = vec![
            cand(1, 9, 1, 10), // resident
            cand(2, 9, 1, 10), // inflight
            cand(3, 9, 1, 10), // bad
            cand(4, 1, 1, 10),
            cand(4, 8, 1, 10), // duplicate of 4 with a longer streak wins ordering
        ];
        let got = plan_loads(&cands, |p| p == 1, |p| p == 2, |p| p == 3, 1_000);
        assert_eq!(got, vec![4]);
    }

    #[test]
    fn empty_after_filters_is_empty() {
        let cands = vec![cand(1, 1, 1, 10)];
        assert!(plan_loads(&cands, |_| true, |_| false, |_| false, 1_000).is_empty());
        assert!(plan_loads(&[], |_| false, |_| false, |_| false, 1_000).is_empty());
    }
}
