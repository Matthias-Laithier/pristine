type SkipRanges = tuple[tuple[int, int], ...]
type ExpiryRange = tuple[int, int] | None
type TimelineEntry[T] = tuple[int, ExpiryRange, SkipRanges, T]


def is_active_entry(start: int, expiry: ExpiryRange, skips: SkipRanges, byte: int) -> bool:
    if start > byte or (expiry is not None and byte >= expiry[1]):
        return False
    return not any(lo <= byte < hi for lo, hi in skips)


def latest_entry_before[T](entries: list[TimelineEntry[T]], byte: int, *, default: T) -> T:
    best_pos, value = -2, default
    for start, expiry, skips, entry in entries:
        if start >= best_pos and is_active_entry(start, expiry, skips, byte):
            best_pos, value = start, entry
    return value


def cap_branch_entries[T](
    entries: list[TimelineEntry[T]], branch_range: ExpiryRange, *, before_byte: int
) -> list[TimelineEntry[T]]:
    if branch_range is None:
        return entries
    b_start, b_end = branch_range
    return [
        (s, branch_range, skips, v) if (exp is None and b_start <= s <= before_byte <= b_end) else (s, exp, skips, v)
        for s, exp, skips, v in entries
    ]


def _entry_active_at_end(exp: ExpiryRange, skips: SkipRanges, start_byte: int, end_byte: int) -> bool:
    covers = exp is None or (exp[0] <= start_byte and exp[1] >= end_byte)
    return covers and not any(lo < end_byte < hi for lo, hi in skips)


def branch_ends_cleared[T](entries: list[TimelineEntry[T]], start_byte: int, end_byte: int, cleared_value: T) -> bool:
    best_start, best_val = -2, cleared_value
    for s, exp, skips, v in entries:
        if start_byte <= s <= end_byte and s >= best_start and _entry_active_at_end(exp, skips, start_byte, end_byte):
            best_start, best_val = s, v
    return best_start >= start_byte and best_val == cleared_value
