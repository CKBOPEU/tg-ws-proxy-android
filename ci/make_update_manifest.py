"""Create the stable update descriptor from the compiled release binary."""
import hashlib
import json
from pathlib import Path
import re
import sys

MAX_APK_BYTES = 128 * 1024 * 1024

def make_manifest(tag: str, apk: Path) -> dict:
    if re.fullmatch(r"v[0-9]+(?:\.[0-9]+){2}", tag) is None:
        raise ValueError("Expected a stable vMAJOR.MINOR.PATCH tag")
    if apk.name != f"tg-ws-proxy-{tag[1:]}-universal.apk" or not apk.is_file():
        raise ValueError("Expected the matching universal release APK")
    size = apk.stat().st_size
    if not 0 < size <= MAX_APK_BYTES:
        raise ValueError("APK size outside accepted range")
    with apk.open("rb") as stream:
        digest = hashlib.file_digest(stream, "sha256").hexdigest()
    return {"schema": 1, "tag": tag, "sha256": digest, "size": size}

if __name__ == "__main__":
    tag, apk, output = sys.argv[1:]
    descriptor = make_manifest(tag, Path(apk))
    Path(output).write_text(json.dumps(descriptor, separators=(",", ":")) + "\n", encoding="utf-8")
