#!/usr/bin/env python3
"""Set the version a site's home page shows.

The four product sites have a landing page (layout `landing`) that shows the current version and, on three of them,
builds the macOS download's address from it. The number is the `version` field of the page's front matter. The feed
scripts (appcast-minnotes.sh, appcast-minrender.sh, appcast-ufb.sh) call this with the page beside the feed they
have just added a release to, so a release cannot leave the home page on the old number.

    python3 packaging/macos/set-home-version.py <home.html> <version>

Only the first `version:` line of the front matter is changed. A page without the field is reported and left alone.
"""
import re
import sys

path, version = sys.argv[1:3]
text = open(path, encoding="utf-8").read()
m = re.match(r"---\n(.*?\n)---\n", text, re.S)
new, n = re.subn(r"(?m)^version:.*$", f'version: "{version}"', m.group(1) if m else "", count=1)
if not n:
    sys.exit(f"{path} has no `version:` field in its front matter - set the home page's version by hand")
open(path, "w", encoding="utf-8").write(text[: m.start(1)] + new + text[m.end(1):])
print(f"set the home page's version to {version} ({path}) - commit it with the feed")
