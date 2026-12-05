#!/usr/bin/env python3
import argparse
import configparser
import pathlib
import re
import sys

PINS = pathlib.Path(__file__).resolve().parent / "helium-pins.ini"
COMMIT = re.compile(r"[0-9a-f]{40}")


def pinned_commit(pins=PINS):
    config = configparser.ConfigParser(interpolation=None)
    config.read(pins)
    commit = config.get("chromium", "commit", fallback="")
    if not COMMIT.fullmatch(commit):
        raise SystemExit(f"chromium-pin.py: {pins} has no 40-hex [chromium] commit")
    return commit


def tagged_commit(listing):
    direct = peeled = ""
    for line in listing.splitlines():
        fields = line.split()
        if len(fields) != 2 or not COMMIT.fullmatch(fields[0]):
            continue
        if fields[1].endswith("^{}"):
            peeled = fields[0]
        else:
            direct = fields[0]
    return peeled or direct


def main():
    parser = argparse.ArgumentParser(
        description="The Chromium commit helium-pins.ini pins: `commit` prints it; `tagged LISTING` prints the commit "
                    "a `git ls-remote` listing of the version's tag names (the peeled one for an annotated tag)")
    sub = parser.add_subparsers(dest="command", required=True)
    sub.add_parser("commit")
    tagged = sub.add_parser("tagged")
    tagged.add_argument("listing")
    args = parser.parse_args()
    if args.command == "commit":
        print(pinned_commit())
    else:
        print(tagged_commit(args.listing))
    return 0


if __name__ == "__main__":
    sys.exit(main())
