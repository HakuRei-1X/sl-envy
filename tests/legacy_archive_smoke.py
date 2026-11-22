"""Verify that the bundled old-format fixture can be read and its media recovered.

This checks archive assumptions without needing Rust; `cargo test` exercises
native conversion and extraction with the same fixture on Windows.
"""
import json
import tempfile
import zipfile
from pathlib import Path

fixture = Path(__file__).parent / "fixtures" / "legacy_text_image.lyricsproj"
assert fixture.is_file(), fixture
with zipfile.ZipFile(fixture) as source:
    assert source.testzip() is None
    project = json.loads(source.read("project.json"))
    assert project["app"] == "Sl-Envy"
    state = json.loads(project["state"])
    assert len(state["cues"]) == 1
    assert state["S"]["lboxAnim"] == "inout"
    names = [record["member"] for record in project["images"]]
    with tempfile.TemporaryDirectory() as d:
        for name in names:
            assert name.startswith("media/") and "/" not in name[6:]
            target = Path(d) / Path(name).name
            target.write_bytes(source.read(name))
            assert target.stat().st_size > 0
print("PASS: original ZIP layout, lyric state, animated-bar metadata, and media member extraction")
