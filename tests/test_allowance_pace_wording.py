"""Compact pace copy preserves forecast semantics and local-time evidence."""
from datetime import UTC, datetime
from html.parser import HTMLParser
from zoneinfo import ZoneInfo


from codex_usage.report_allowance_pace import pace_rows


class PaceMarkup(HTMLParser):
    def __init__(self, html):
        super().__init__()
        self.words = []
        self.times = []
        self.feed(html)

    def handle_data(self, text):
        self.words.append(text)

    def handle_starttag(self, tag, attrs):
        if tag == "time":
            self.times.append(dict(attrs))

    @property
    def text(self):
        return "".join(self.words)


def pace(exhaustion, *, anchor=None, reset=None, name="Recent", span=3600, balance=-1):
    anchor = anchor or datetime(2026, 10, 2, 15, 34, tzinfo=UTC)
    reset = reset or datetime(2026, 10, 7, 19, 50, tzinfo=UTC)
    return {"name": name, "span_seconds": span, "anchor": anchor.timestamp(),
            "reset": reset.timestamp(), "used": 60, "rate": 4,
            "exhaustion": exhaustion.timestamp(), "reset_balance": balance}


def render(rows, *, now=None, timezone="America/Toronto"):
    now = now or datetime.fromtimestamp(rows[0]["anchor"], UTC)
    return PaceMarkup(pace_rows(rows, "fresh", timezone=ZoneInfo(timezone), now=now))


def test_labels_escape_markup_and_forecast_expires_without_sliding():
    row = pace(datetime(2026, 10, 2, 20, 30, tzinfo=UTC), name='<img src="x">')
    html = pace_rows([row], "fresh", timezone=ZoneInfo("America/Toronto"),
                     now=datetime.fromtimestamp(row["anchor"], UTC))
    assert "&lt;img src=&quot;x&quot;&gt;" in html and "<img" not in html
    expired = render([row], now=datetime.fromtimestamp(row["anchor"]+1800, UTC))
    assert "Forecast awaiting fresh capture" in expired.text
    assert not expired.times
