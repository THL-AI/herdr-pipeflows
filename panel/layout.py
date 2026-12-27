#!/usr/bin/env python3
"""Writes the layout `pipelines`: Herdr's own window with a Terminals | Pipelines switch in its sidebar.

It is made from Herdr's `main` layout and uses Herdr's own mods, so it changes when Herdr does. The panel runs this at
every start of the app. If `main` no longer looks as expected, the last good file stays."""
import json
import os
import sys
from pathlib import Path

home = Path(os.environ.get("HERDR_APP_HOME") or Path.home() / ".config/herdr-app")


def find(node, id):
    if node.get("id") == id:
        return node
    return next((x for x in (find(c, id) for c in node.get("children", [])) if x), None)


def block(id, part, **more):
    return {"id": id, "type": "block", **more, "content": {"mod": "pipelines", "props": {"part": part}}}


def build(root):
    side, lists, work, sheet = (find(root, i) for i in ("sidebar", "sidebar-lists", "work", "sheet"))
    if not (side and lists and work and sheet and lists in side["children"] and work in root["children"]):
        sys.exit("Herdr's main layout has changed: the switch does not know where to go")
    line = {"width": 1, "color": "border"}
    desk = {"id": "pl-desk", "type": "column", "resizable": False, "children": [
        block("pl-top", "top", size={"px": 46}, window_drag=True),
        {"id": "pl-body", "type": "row", "resizable": False, "children": [
            {"id": "pl-sheet", "type": "row", "background": "background", "corners": sheet.get("corners"), "divider": line, "children": [
                block("pl-main", "main"), block("pl-feed", "feed", size={"px": 290}, min=200, max=560)]},
            {"id": "pl-right", "type": "row", "size": {"px": 8}, "children": []}]},
        {"id": "pl-bottom", "type": "row", "size": {"px": 8}, "children": []}]}
    i = side["children"].index(lists)
    side["children"][i:i + 1] = [block("pl-switch", "switch", size={"px": 44}),
                                 {"id": "pl-lists", "type": "stack", "active": "sidebar-lists", "children": [lists, block("pl-side", "side")]}]
    i = root["children"].index(work)
    root["children"][i] = {"id": "pl-view", "type": "stack", "active": "work", "children": [work, desk]}
    return {**root, "title": "Herdr + Pipelines"}


if __name__ == "__main__":
    text = json.dumps(build(json.loads((home / "layouts/main.json").read_text())), indent=1)
    file = home / "layouts/pipelines.json"
    if not file.exists() or file.read_text() != text:
        file.with_suffix(".tmp").write_text(text)
        file.with_suffix(".tmp").rename(file)
