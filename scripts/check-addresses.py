#!/usr/bin/env python3
"""Fails if a file holds an IP address that could belong to a real machine.

Allowed: loopback, unspecified and the ranges reserved for documentation.
Checks every file tracked by git, or only the files given as arguments.
"""

import ipaddress
import re
import subprocess
import sys

CANDIDATE = re.compile(
    r"(?<![\w.])\d{1,3}(?:\.\d{1,3}){3}(?!\w|\.\d)"
    r"|(?<![\w:])[0-9a-fA-F:]*:[0-9a-fA-F:]*:[0-9a-fA-F:.]*(?![\w:])"
)
DOCUMENTATION = [
    ipaddress.ip_network(network)
    for network in ("192.0.2.0/24", "198.51.100.0/24", "203.0.113.0/24", "2001:db8::/32")
]


def is_allowed(address):
    return (
        address.is_loopback
        or address.is_unspecified
        or any(address in network for network in DOCUMENTATION)
    )


def addresses(line):
    for text in CANDIDATE.findall(line):
        try:
            yield ipaddress.ip_address(text)
        except ValueError:
            continue


def main():
    files = sys.argv[1:]
    if not files:
        listed = subprocess.run(["git", "ls-files", "-z"], capture_output=True, check=True)
        files = [name for name in listed.stdout.decode().split("\0") if name]

    found = False
    for name in files:
        with open(name, encoding="utf-8", errors="ignore") as file:
            for number, line in enumerate(file, start=1):
                for address in addresses(line):
                    if not is_allowed(address):
                        found = True
                        print(f"{name}:{number}: {address}", file=sys.stderr)
    if found:
        sys.exit(1)
    print("addresses: ok")


main()
