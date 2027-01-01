#!/usr/bin/env python3
"""Lay out the macOS DMG's window: its size, its picture and where each icon sits.

    dmg-layout.py write <volume>    write <volume>/.DS_Store
    dmg-layout.py check <volume>    fail unless <volume> holds that layout

Finder keeps a folder's view in a `.DS_Store`. Writing that file directly means
no Finder, no Apple events and no logged-in screen, which a CI runner may not
have. scripts/make-dmg.sh runs this on the mounted image, where the picture
already is: the reference to it holds the volume's own name and dates.

Needs the `ds_store` and `mac_alias` packages, from `nix develop .#dmg`.
"""

import os
import sys

from ds_store import DSStore
from mac_alias import Alias

# In points. ICONS are the icons' centres, and graphics-sources/dmg-background.svg
# is drawn around them: move both together.
WIDTH, HEIGHT = 720, 500
TITLE_BAR = 28
ICON_SIZE = 96
TEXT_SIZE = 12
ICONS = {
    "Ledgeline.app": (180, 126),
    "Applications": (540, 126),
    "Ledgeline Invoicer.app": (180, 352),
    "Ledgeline Reporter.app": (540, 352),
}
PICTURE = ".background/background.tiff"

WINDOW = {
    "WindowBounds": f"{{{{200, 160}}, {{{WIDTH}, {HEIGHT + TITLE_BAR}}}}}",
    "ShowToolbar": False,
    "ShowSidebar": False,
    "ContainerShowSidebar": False,
    "ShowStatusBar": False,
    "ShowPathbar": False,
    "ShowTabView": False,
    "PreviewPaneVisibility": False,
    "SidebarWidth": 180,
}


def icon_view(picture: bytes) -> dict:
    return {
        "viewOptionsVersion": 1,
        "arrangeBy": "none",
        "iconSize": float(ICON_SIZE),
        "textSize": float(TEXT_SIZE),
        "labelOnBottom": True,
        "showIconPreview": False,
        "showItemInfo": False,
        "gridSpacing": 100.0,
        "gridOffsetX": 0.0,
        "gridOffsetY": 0.0,
        "scrollPositionX": 0.0,
        "scrollPositionY": 0.0,
        "backgroundType": 2,  # a picture
        "backgroundColorRed": 1.0,
        "backgroundColorGreen": 1.0,
        "backgroundColorBlue": 1.0,
        "backgroundImageAlias": picture,
    }


def write(volume: str) -> None:
    picture = Alias.for_file(os.path.join(volume, PICTURE)).to_bytes()
    with DSStore.open(os.path.join(volume, ".DS_Store"), "w+") as store:
        store["."]["vSrn"] = ("long", 1)
        store["."]["bwsp"] = WINDOW
        # No `pBBk` (the same reference as a bookmark), which other tools may
        # still write: with one there, Finder shows no picture from macOS 26.2 on.
        store["."]["icvp"] = icon_view(picture)
        store["."]["icvl"] = (b"type", b"icnv")
        for name, centre in ICONS.items():
            store[name]["Iloc"] = centre


def check(volume: str) -> None:
    for name in (*ICONS, PICTURE):
        if not os.path.exists(os.path.join(volume, name)):
            sys.exit(f"dmg-layout: {name} is not on {volume}")
    with DSStore.open(os.path.join(volume, ".DS_Store"), "r") as store:
        placed = {name: tuple(store[name]["Iloc"][:2]) for name in ICONS}
        window = store["."]["bwsp"]
        picture = Alias.from_bytes(store["."]["icvp"]["backgroundImageAlias"])
    if placed != ICONS or window != WINDOW:
        sys.exit(f"dmg-layout: unexpected layout: {placed} {window}")
    target = os.fsdecode(picture.target.posix_path)
    if target.strip("/") != PICTURE:
        sys.exit(f"dmg-layout: the picture is {target!r}, not {PICTURE}")
    print(f"dmg-layout: {len(placed)} icons placed over {PICTURE}")


if __name__ == "__main__":
    if len(sys.argv) != 3 or sys.argv[1] not in ("write", "check"):
        sys.exit(__doc__)
    {"write": write, "check": check}[sys.argv[1]](sys.argv[2])
