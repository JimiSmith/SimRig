#!/usr/bin/env python3
"""Reads and prints the settings of a VRS DirectForce Pro base (docs/protocols/vrs.md).

Read only: it sends the requests in READ_COMMANDS and refuses any other, because the same report
also carries saving, constant force, factory reset and firmware update commands.
"""

import argparse
import fcntl
import glob
import gzip
import os
import random
import re
import struct
import sys
import time
import zlib

BASE = "0483:A355"

REPORT = 0x66
SIZE = 512
HEAD = 32
CRC_AT = 508
MAX_PAYLOAD = CRC_AT - HEAD

LOCK, UNLOCK, HEADER, PROFILE, VERSIONS, SCHEMA = 0x00, 0x01, 0x02, 0x04, 0x07, 0x0E
READ_COMMANDS = {
    LOCK: "lock",
    UNLOCK: "unlock",
    HEADER: "header",
    PROFILE: "profile",
    VERSIONS: "versions",
    SCHEMA: "schema",
}
# The session in the answer to an unlock: nobody holds the base any more.
NOBODY = 0xFFFFFFFF


def frame(command, session, request, sequence, offset, payload):
    if command not in READ_COMMANDS:
        raise ValueError(f"command {command:#04x} is not a read: refused")
    if len(payload) > MAX_PAYLOAD:
        raise ValueError("the payload does not fit in one report")
    head = struct.pack(
        "<BBIHHIIB", REPORT, command, session, len(payload), offset, request, sequence, 1
    )
    body = head.ljust(HEAD, b"\0") + payload.ljust(MAX_PAYLOAD, b"\0")
    return body + struct.pack("<I", zlib.crc32(body))


def feature_ioctl(number):
    """HIDIOCSFEATURE (6) or HIDIOCGFEATURE (7) for a report of SIZE bytes."""
    return 0xC0000000 | SIZE << 16 | ord("H") << 8 | number


class Base:
    def __init__(self, path):
        self.fd = os.open(path, os.O_RDWR | os.O_CLOEXEC)
        self.session = random.getrandbits(31)
        self.request = random.getrandbits(31)
        self.sequence = 0

    def ask(self, command, offset=0, payload=b""):
        """The payload of the answer, once its CRC, command and session are right."""
        name = READ_COMMANDS.get(command)
        sent = frame(command, self.session, self.request, self.sequence, offset, payload)
        self.sequence += 1
        fcntl.ioctl(self.fd, feature_ioctl(6), bytearray(sent))
        for _ in range(20):
            time.sleep(0.005)
            answer = bytearray(SIZE)
            answer[0] = REPORT
            fcntl.ioctl(self.fd, feature_ioctl(7), answer)
            _, answered, session, length = struct.unpack_from("<BBIH", answer)
            crc = struct.unpack_from("<I", answer, CRC_AT)[0]
            if crc != zlib.crc32(answer[:CRC_AT]) or answered != command or length > MAX_PAYLOAD:
                continue
            if session != (NOBODY if command == UNLOCK else self.session):
                raise RuntimeError(f"{name}: another program holds the base")
            return bytes(answer[HEAD : HEAD + length])
        raise RuntimeError(f"{name}: no valid answer")

    def schema(self):
        parts = b""
        while True:
            part = self.ask(SCHEMA, offset=len(parts))
            parts += part
            if len(part) < MAX_PAYLOAD:
                return parts


def varint(data, at):
    value = shift = 0
    while True:
        byte = data[at]
        at += 1
        value |= (byte & 0x7F) << shift
        shift += 7
        if byte < 0x80:
            return value, at


def fields(data):
    """The fields of a protobuf message by number, repeated ones overwritten."""
    found, at = {}, 0
    while at < len(data):
        key, at = varint(data, at)
        if key & 7 == 0:
            value, at = varint(data, at)
            value -= value >> 63 << 64
        elif key & 7 == 2:
            length, at = varint(data, at)
            value = data[at : at + length]
            at += length
        elif key & 7 == 5:
            value = struct.unpack_from("<f", data, at)[0]
            at += 4
        else:
            raise ValueError(f"wire type {key & 7}")
        found[key >> 3] = value
    return found


def settings_of(proto):
    """Number to (name, type, minimum, maximum), and the enums, of the schema's SettingsProfile."""
    text = re.sub(r"/\*.*?\*/|//[^\n]*", "", proto, flags=re.S)
    body = re.search(r"message SettingsProfile \{(.*?)\n\}", text, re.S).group(1)
    enums = {
        name: {int(number): value for value, number in re.findall(r"(\w+)\s*=\s*(\d+)\s*;", values)}
        for name, values in re.findall(r"enum (\w+) \{(.*?)\}", body, re.S)
    }
    limit = lambda options, end: (re.search(rf"\.{end} = (-?\d+)", options) or [None, ""])[1]
    settings = {
        int(number): (name, kind, limit(options, "min"), limit(options, "max"))
        for kind, name, number, options in re.findall(
            r"optional (\w+) (\w+) = (\d+) \[(.*?)\];", body, re.S
        )
    }
    return settings, enums


def find_base():
    for node in sorted(glob.glob("/sys/class/hidraw/hidraw*")):
        if f":{BASE}." in os.path.realpath(f"{node}/device").upper():
            return f"/dev/{os.path.basename(node)}"
    sys.exit("No VRS wheel base found.")


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--schema", action="store_true", help="print the base's schema as it is")
    options = parser.parse_args()

    base = Base(find_base())
    base.ask(LOCK)
    try:
        proto = gzip.decompress(base.schema()).decode()
        header = fields(base.ask(HEADER))
        versions = fields(base.ask(VERSIONS))
        count, active = header.get(1, 0), header.get(2, 0)
        # The request is a SettingsProfileHeader: the profile's number is its field 1.
        profiles = [
            fields(base.ask(PROFILE, payload=bytes([0x08, number]) if number else b""))
            for number in range(min(count, 0x80))
        ]
    finally:
        base.ask(UNLOCK)

    if options.schema:
        print(proto)
        return
    for number, name in ((1, "hardware"), (2, "firmware"), (3, "bootloader")):
        version = fields(versions.get(number, b""))
        print(f"{name} {version.get(1, 0)}.{version.get(2, 0)}")
    settings, enums = settings_of(proto)
    for number, profile in enumerate(profiles):
        name = fields(profile.get(1, b"")).get(2, b"").decode(errors="replace")
        print(f"\nprofile {number} {name!r}{' (active)' if number == active else ''}")
        for field, (setting, kind, low, high) in sorted(settings.items()):
            value = profile.get(field, "not given")
            print(f"  {setting:22} {enums.get(kind, {}).get(value, value):<28} {low}..{high}".rstrip(" ."))


if __name__ == "__main__":
    main()
