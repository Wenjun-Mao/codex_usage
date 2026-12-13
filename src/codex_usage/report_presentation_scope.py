"""Clock and settings evidence for retaining a verified dashboard view."""
from datetime import datetime, time, timedelta


def presentation_scope(now, timezone, auto_transitions, ledger_instance):
    date = now.astimezone(timezone).date()
    start = datetime.combine(date, time.min, tzinfo=timezone)
    return {
        "timezone": str(timezone),
        "day_start": start.timestamp(),
        "day_end": (start + timedelta(days=1)).timestamp(),
        "auto_transitions": auto_transitions,
        "ledger_instance": ledger_instance,
    }
