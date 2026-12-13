"""Exact, compact group ordering for causal pace preparation.

The checkpoint contains integer layout references into the current raw
series, never another copy of quota observations. Quota journal certificates
prove the old raw points and their tie order before a layout can be reused.
"""
from itertools import chain, groupby

from codex_usage.allowance_models import QuotaObservation
from codex_usage.allowance_windows import seconds

# Put an independent ceiling on the integer layout. The existing serialized
# cache also enforces its per-entry limit over the complete checkpoint.
MAX_LAYOUT_RUNS = 131_072


def _runs(indices):
    result = []
    for index in indices:
        if result and index == result[-1][0] + result[-1][1]:
            result[-1][1] += 1
        else:
            if len(result) == MAX_LAYOUT_RUNS:
                return None
            result.append([index, 1])
    return result


def _sort_groups(points, indices):
    """Store singleton groups as their existing point."""
    from codex_usage.allowance_pace_evidence import Group
    first = {}
    for point, index in zip(points, indices, strict=True):
        first.setdefault(point, index)
    ordered = sorted(first, key=lambda point: (seconds(point), point.slot))
    groups, collisions = [], []
    offset = 0
    for stamp, same_time in groupby(ordered, seconds):
        point = next(same_time)
        rest = tuple(same_time)
        if rest:
            groups.append(Group.from_points(stamp, (point, *rest)))
            collisions.append([offset, 1 + len(rest)])
        else:
            groups.append(point)
        offset += 1 + len(rest)
    return groups, [first[point] for point in ordered], collisions


def _restore_layout(points, end, saved_count, runs, collisions):
    from codex_usage.allowance_pace_evidence import Group

    if saved_count == len(points):
        prefix, indices, tail, tail_indices = points, range(saved_count), [], []
    else:
        prefix, indices, tail, tail_indices = [], [], [], []
        for index, point in enumerate(points):
            if seconds(point) <= end:
                prefix.append(point)
                indices.append(index)
            else:
                tail.append(point)
                tail_indices.append(index)
        if len(prefix) != saved_count:
            raise ValueError("Changed raw pace prefix")
    ordered, prefix_positions = [], []
    if not runs or len(runs) > MAX_LAYOUT_RUNS:
        raise ValueError("Invalid pace layout")
    for first, count in runs:
        if type(first) is not int or type(count) is not int or not 0 <= first < first + count <= saved_count:
            raise ValueError("Invalid pace layout range")
        ordered.extend(prefix[first:first + count])
        if tail:
            prefix_positions.extend(indices[first:first + count])
        if len(ordered) > saved_count:
            raise ValueError("Invalid pace layout length")
    groups, start = [], 0
    for offset, length in collisions:
        if (type(offset) is not int or type(length) is not int or length < 2
                or not start <= offset < offset + length <= len(ordered)):
            raise ValueError("Invalid pace collision")
        groups.extend(ordered[start:offset])
        same_time = ordered[offset:offset + length]
        groups.append(Group.from_points(seconds(same_time[0]), same_time))
        start = offset + length
    groups.extend(ordered[start:])
    return groups, prefix_positions, tail, tail_indices


def prepare_groups(points, checkpoint):
    """Rebuild ambiguous inputs; sort and group only a proven changed suffix."""
    saved = checkpoint.saved_prefix() if checkpoint is not None else None
    if saved is not None:
        try:
            raw_count, runs, collisions = saved["layout"]
            if type(raw_count) is not int or not 0 < raw_count <= len(points):
                raise ValueError("Invalid raw pace count")
            prefix, positions, tail, tail_indices = _restore_layout(
                points, saved["end"], raw_count, runs, collisions)
            if len(prefix) != saved["count"] or group_time(prefix[-1]) != saved["end"]:
                raise ValueError("Invalid pace prefix endpoint")
        except (KeyError, TypeError, ValueError, IndexError):
            pass
        else:
            if not tail:
                return prefix, saved["layout"]
            tail_groups, tail_order, suffix_collisions = _sort_groups(tail, tail_indices)
            offset = len(positions)
            combined = _runs(chain(positions, tail_order))
            layout = None if combined is None else [len(points), combined,
                [*collisions, *([start + offset, length] for start, length in suffix_collisions)]]
            return prefix + tail_groups, layout
    groups, positions, collisions = _sort_groups(points, range(len(points)))
    runs = _runs(positions) if checkpoint is not None else None
    return groups, None if runs is None else [len(points), runs, collisions]


def group_time(value):
    return seconds(value) if isinstance(value, QuotaObservation) else value.time


def group_point(value):
    return value if isinstance(value, QuotaObservation) else value.point


def group_conflict(value):
    return not isinstance(value, QuotaObservation) and value.conflict


def group_contains(value, point):
    return value == point if isinstance(value, QuotaObservation) else point in value.members
