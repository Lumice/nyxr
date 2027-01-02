#!/usr/bin/env python3
"""Write Flatpak sources for the crates.io packages pinned in Cargo.lock."""

import json
from pathlib import Path
import tomllib

CONFIG = """[source.crates-io]
replace-with = "vendored-sources"

[source.vendored-sources]
directory = "cargo/vendor"
"""


def sources(lock):
    yield {"type": "inline", "contents": CONFIG, "dest": "cargo", "dest-filename": "config.toml"}
    for package in lock["package"]:
        source = package.get("source")
        if source is None:
            continue  # Local packages, including the patched str0m, come from the source archive.
        name = package["name"]
        version = package["version"]
        if source != "registry+https://github.com/rust-lang/crates.io-index":
            raise SystemExit(f"Unsupported Cargo source for {name} {version}: {source}")
        crate = f"{name}-{version}"
        checksum = package["checksum"]
        dest = f"cargo/vendor/{crate}"
        yield {
            "type": "archive",
            "archive-type": "tar-gzip",
            "url": f"https://static.crates.io/crates/{name}/{crate}.crate",
            "sha256": checksum,
            "dest": dest,
        }
        yield {
            "type": "inline",
            "contents": json.dumps({"package": checksum, "files": {}}),
            "dest": dest,
            "dest-filename": ".cargo-checksum.json",
        }


if __name__ == "__main__":
    with (Path(__file__).resolve().parents[1] / "Cargo.lock").open("rb") as file:
        print(json.dumps(list(sources(tomllib.load(file))), indent=4))
