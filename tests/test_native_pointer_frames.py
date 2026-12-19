"""Native hover timing spans real input and style, before frame evidence."""
import asyncio
from pathlib import Path

import pytest

from release_tooling_support import load_tool

hover = load_tool("breakdown_native_hover")


def bucket(i):
    hit = {"attributes": ["class", "ub-hover-hit", "title", ""]}
    link = {"nodeId": i, "backendNodeId": i, "attributes": ["class", "ub-hover-target"], "children": [hit]}
    tip = {"nodeId": 10 + i, "attributes": ["class", "ub-hover-tooltip"]}
    return {"attributes": ["class", "ub-hover-bucket"], "children": [link, tip]}


class Pointer:
    def __init__(self, *, dispatch=0, style=0, lose_frame=False):
        self.page = self
        self.clock = 0
        self.active = 0
        self.dispatch = dispatch
        self.style = style
        self.lose_frame = lose_frame
        self.moves = []
        self.frames = []

    async def chart(self):
        return {"children": [bucket(1), bucket(2)]}

    async def send(self, method, params=None):
        if method == "DOM.getContentQuads":
            x = params["nodeId"]
            return {"quads": [[x, 1, x, 1, x, 1, x, 1]]}
        if method == "DOM.getNodeForLocation":
            return {"backendNodeId": params["x"]}
        if method == "Input.dispatchMouseEvent":
            self.active = int(params["x"])
            self.moves.append(self.active)
            if self.active:
                self.clock += self.dispatch
        if method == "CSS.getComputedStyleForNode":
            visible = params["nodeId"] == 10 + self.active
            if visible:
                self.clock += self.style
            return {"computedStyle": [
                {"name": "opacity", "value": "1" if visible else "0"},
                {"name": "visibility", "value": "visible" if visible else "hidden"},
            ]}
        if method == "DOM.focus":
            self.active = params["nodeId"]
        if method == "Input.dispatchKeyEvent" and params["type"] == "keyDown":
            assert params["key"] == "Tab"
            self.active += 1

    async def screenshot(self, *, path, timeout):
        self.frames.append((Path(path).name, self.active))
        self.clock += .4
        if self.lose_frame:
            self.active = 0


def check(monkeypatch, pointer):
    monkeypatch.setattr(hover, "perf_counter", lambda: pointer.clock)
    return asyncio.run(hover.check_native_hover(pointer, Path("native-hover-tab.png")))


def test_capture_each_tooltip_before_pointer_exit_and_retain_tab(monkeypatch):
    pointer = Pointer(dispatch=.02, style=.01)
    evidence = check(monkeypatch, pointer)
    assert pointer.frames == [("native-hover-pointer-1.png", 1), ("native-hover-pointer-2.png", 2),
                              ("native-hover-tab.png", 2)]
    assert pointer.moves == [0, 1, 0, 0, 2, 0]
    assert evidence["hover_seconds"] == pytest.approx([.03, .03])
    assert evidence["dispatch_seconds"] == pytest.approx([.02, .02])


@pytest.mark.parametrize("dispatch,style", [(.25, 0), (.6, .005), (.125, .125), (0, .3)])
def test_late_input_or_style_fails_before_screenshot_without_retry(monkeypatch, dispatch, style):
    pointer = Pointer(dispatch=dispatch, style=style)
    with pytest.raises(AssertionError, match="dispatch_seconds"):
        check(monkeypatch, pointer)
    assert pointer.frames == []
    assert pointer.moves == [0, 1]


def test_transient_tooltip_cannot_pass_on_pre_frame_style(monkeypatch):
    pointer = Pointer(lose_frame=True)
    with pytest.raises(AssertionError, match="pointer frame"):
        check(monkeypatch, pointer)
    assert pointer.moves == [0, 1]
