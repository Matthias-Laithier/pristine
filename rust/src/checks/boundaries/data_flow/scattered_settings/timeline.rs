//! SAFE-1 timeline entries: latest active value at a byte offset, branch
//! capping, and branch-end clearing.

pub type SkipRanges = Vec<(usize, usize)>;
pub type ExpiryRange = Option<(usize, usize)>;
pub type TimelineEntry<T> = (usize, ExpiryRange, SkipRanges, T);

pub fn is_active_entry(start: usize, expiry: ExpiryRange, skips: &[(usize, usize)], byte: usize) -> bool {
    if start > byte || expiry.is_some_and(|(_, end)| byte >= end) {
        return false;
    }
    !skips.iter().any(|(lo, hi)| *lo <= byte && byte < *hi)
}

pub fn latest_entry_before<T: Copy>(entries: &[TimelineEntry<T>], byte: usize, default: T) -> T {
    let mut best_pos: isize = -2;
    let mut value = default;
    for (start, expiry, skips, entry) in entries {
        if (*start as isize) >= best_pos && is_active_entry(*start, *expiry, skips, byte) {
            best_pos = *start as isize;
            value = *entry;
        }
    }
    value
}

pub fn cap_branch_entries<T: Copy>(
    entries: &[TimelineEntry<T>],
    branch_range: ExpiryRange,
    before_byte: usize,
) -> Vec<TimelineEntry<T>> {
    let Some((branch_start, branch_end)) = branch_range else {
        return entries.to_vec();
    };
    entries
        .iter()
        .map(|(start, expiry, skips, value)| {
            if expiry.is_none() && branch_start <= *start && *start <= before_byte && before_byte <= branch_end {
                (*start, Some(branch_range.expect("branch range")), skips.clone(), *value)
            } else {
                (*start, *expiry, skips.clone(), *value)
            }
        })
        .collect()
}

fn entry_active_at_end(expiry: ExpiryRange, skips: &[(usize, usize)], start_byte: usize, end_byte: usize) -> bool {
    let covers = expiry.is_none_or(|(lo, hi)| lo <= start_byte && hi >= end_byte);
    covers && !skips.iter().any(|(lo, hi)| *lo < end_byte && end_byte < *hi)
}

pub fn branch_ends_cleared<T: Copy + PartialEq>(
    entries: &[TimelineEntry<T>],
    start_byte: usize,
    end_byte: usize,
    cleared: T,
) -> bool {
    let mut best_start: isize = -2;
    let mut best_value: T = cleared;
    for (start, expiry, skips, value) in entries {
        if start_byte <= *start
            && *start <= end_byte
            && (*start as isize) >= best_start
            && entry_active_at_end(*expiry, skips, start_byte, end_byte)
        {
            best_start = *start as isize;
            best_value = *value;
        }
    }
    best_start >= start_byte as isize && best_value == cleared
}
