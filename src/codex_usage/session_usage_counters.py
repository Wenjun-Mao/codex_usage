"""Cumulative token counters across ordinary, missing-opening and recovered pages."""
from dataclasses import dataclass

from codex_usage.models import TokenUsage
from codex_usage.session_history_gap import COUNTERS, observe_gap_counter, verified_counter
from codex_usage.session_history_models import PaginatedHistoryError
from codex_usage.session_parser_safety import AppendCheckpointMismatch


RECOVERY_CONFLICT = "unverified row in recovered continuation"


@dataclass(slots=True)
class UsageCounters:
    previous: TokenUsage | None
    baseline_pending: bool
    gap_ordinal: int | None
    rebound_ordinal: int | None

    def malformed(self):
        if self.rebound_ordinal is not None:
            raise AppendCheckpointMismatch(RECOVERY_CONFLICT)
        if self.gap_ordinal is not None:
            self.previous = None

    def admit_recovered(self, obj, payload, timestamp):
        """Validate a complete row before changing any parser, quota or timing state."""
        ordinal = obj.get("ordinal")
        if type(ordinal) is not int or ordinal < 0:
            raise AppendCheckpointMismatch(RECOVERY_CONFLICT)
        counter = obj.get("type") == "event_msg" and payload.get("type") == "token_count"
        info = payload.get("info") if counter else None
        if info is not None and not isinstance(info, dict):
            raise AppendCheckpointMismatch(RECOVERY_CONFLICT)
        raw = info.get("total_token_usage") if info else None
        if raw is None and info and info.get("last_token_usage") is not None:
            raise AppendCheckpointMismatch(RECOVERY_CONFLICT)
        # Ignore replayed context as well as repeated counters, even after restart.
        if ordinal <= self.rebound_ordinal:
            if raw is not None:
                replay = verified_counter(raw)
                if replay is None or self.previous is None or any(
                        getattr(replay, k) > getattr(self.previous, k) for k in COUNTERS):
                    raise AppendCheckpointMismatch(RECOVERY_CONFLICT)
            return False, None
        if obj.get("type") == "session_meta":
            raise AppendCheckpointMismatch(RECOVERY_CONFLICT)
        delta = None
        if raw is not None:
            # A copied suffix cannot lower the high-water mark, even if the
            # copy numbers the repeated events with newer ordinals.
            previous = self.previous
            current = verified_counter(raw)
            if current is None or previous is None or timestamp is None or any(
                    getattr(current, k) < getattr(previous, k) for k in COUNTERS):
                raise AppendCheckpointMismatch(RECOVERY_CONFLICT)
            delta = current.positive_delta(previous)
            if ((delta is None and current != previous)
                    or (delta is not None and verified_counter(delta.to_dict()) is None)):
                raise AppendCheckpointMismatch(RECOVERY_CONFLICT)
            self.previous = current
            if self.gap_ordinal is not None:
                self.gap_ordinal = ordinal
        self.rebound_ordinal = ordinal
        return True, delta

    def observe(self, raw, ordinal, timestamp, speed):
        previous = self.previous
        if self.gap_ordinal is not None:
            self.previous, self.gap_ordinal, delta = observe_gap_counter(
                raw, ordinal, self.gap_ordinal, previous)
            if delta is None or timestamp is None:
                if self.previous != previous or self.previous is None or timestamp is None:
                    speed.dirty()
                return None
            return delta

        current = TokenUsage.from_mapping(raw)
        if self.baseline_pending:
            if any(getattr(current, k) < getattr(previous, k) for k in COUNTERS):
                raise PaginatedHistoryError("paginated_history_counter_precedes_baseline")
            self.baseline_pending = False
        if previous and speed.matched is not None and any(
                getattr(current, k) < getattr(previous, k) for k in COUNTERS if k != "total_tokens"):
            speed.matched["reason"] = "nonmonotonic_usage"
        self.previous = current
        return current.positive_delta(previous)
