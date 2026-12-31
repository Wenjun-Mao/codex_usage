"""Independent expectations for the disposable UTC breakdown journey."""
from datetime import date, timedelta

from .policy import digest, require


def validate_actions(inputs):
    require(isinstance(inputs, list) and len(inputs) == 21, "Missing native inputs")
    origin = date.fromisoformat(inputs[0]["requested"]["state"]["day"])
    today = origin.isoformat()
    yesterday = (origin - timedelta(days=1)).isoformat()
    # The first hour populated by the UTC fixture is 01:00. The first
    # project is also the largest. Neither chart bar has unique link text.
    changes = [
        ("Tokens", {"basis": "selected", "day": today, "metric": "tokens", "view": "time",
                    "grain": "daily", "group": "model", "overlay": "weekly", "project": "", "detail": ""}),
        ("Project", {"group": "project"}),
        ("Estimated credits", {"metric": "credits"}),
        ("API cost", {"metric": "cost"}),
        ("Projects", {"view": "project"}),
        ("Estimated credits", {"metric": "credits"}),
        ("Tokens", {"metric": "tokens"}),
        ("Other", {"detail": "other"}),
        ("Time", {"view": "time"}),
        ("Hourly", {"grain": "hourly", "detail": ""}),
        ("Previous", {"day": (origin - timedelta(days=7)).isoformat()}),
        ("Next", {"day": today}),
        ("Credit balance", {"overlay": "balance"}),
        ("None", {"overlay": "none"}),
        ("Weekly allowance", {"overlay": "weekly"}),
        ("Daily", {"grain": "daily"}),
        ("Yesterday", {"day": yesterday, "detail": f"day:{yesterday}", "grain": "hourly"}),
        ("01:00 UTC", {"detail": f"hour:{yesterday}T01:00:00+00:00"}),
        ("Projects", {"view": "project"}),
        ("project-00", {"view": "time", "project": "/synthetic/project-00", "detail": ""}),
        ("Daily", {"grain": "daily"}),
    ]
    expected = {}
    prior = None
    for index, (item, (label, change)) in enumerate(zip(inputs, changes, strict=True)):
        expected.update(change)
        request, rendered = item["requested"], item["rendered"]
        require(item.get("label") == label and request["state"] == rendered["state"] == expected,
                f"Wrong native action or rendered state at {index}: {label}")
        require(digest(request["scope"]) != digest(rendered["scope"])
                and (prior is None or request["scope"] == prior["scope"]),
                "Native action scope did not follow the previous report")
        if index == len(changes) - 1:
            require(item.get("keyboard") is True and item.get("before") == prior,
                    "Missing native keyboard transition")
        prior = rendered
