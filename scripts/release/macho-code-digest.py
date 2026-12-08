"""Prints one SHA-256 per architecture of a Mach-O file (thin or universal) over what signing doesn't change, so two
builds of one binary signed differently print the same lines and a different binary doesn't:
  - the header and every load command but LC_CODE_SIGNATURE, with __LINKEDIT's vmsize and filesize zeroed (the
    signature's size moves them);
  - every segment's bytes, __TEXT after the load commands and __LINKEDIT only up to where the signature begins,
    without its trailing zero bytes (codesign pads an unsigned binary's __LINKEDIT to 16 bytes before the signature).
Every range is checked against the slice, sizeofcmds and each command's own cmdsize before it is read. A universal
file's arch table must hold each slice whole, aligned, apart from the others and with its header's CPU type and full
subtype (capability bits included), which go into the digest.

  python3 -I scripts/release/macho-code-digest.py <binary>
  python3 -I scripts/release/macho-code-digest.py --tree <folder>   every Mach-O under it (_CodeSignature left out),
                                                                    one "<path> <arch> <sha256>" per line, and one
                                                                    "<path> -> <target>" per link, which must
                                                                    resolve to something inside the folder

Exits 2 with a message when a file isn't a Mach-O it can read."""
import hashlib
import os
import struct
import sys

FAT_MAGIC = 0xCAFEBABE
FAT_MAGIC_64 = 0xCAFEBABF
MH_MAGIC_64 = 0xFEEDFACF
MH_MAGIC = 0xFEEDFACE
LC_SEGMENT = 0x1
LC_SEGMENT_64 = 0x19
LC_CODE_SIGNATURE = 0x1D
MAX_COMMANDS = 4096
MAX_ARCHS = 16
MAX_ALIGN = 20
SEGMENT_64_SIZE = 72
SEGMENT_SIZE = 56
LINKEDIT_DATA_SIZE = 16


class Unreadable(Exception):
    pass


def need(condition, message):
    if not condition:
        raise Unreadable(message)


def slice_digest(data, offset, size):
    need(offset >= 0 and size >= 32 and offset + size <= len(data), "a slice runs past the file")
    end_of_slice = offset + size
    (magic,) = struct.unpack_from("<I", data, offset)
    if magic == MH_MAGIC_64:
        header = 32
    elif magic == MH_MAGIC:
        header = 28
    else:
        raise Unreadable(f"no Mach-O header at {offset}")
    cputype, cpusubtype, filetype, ncmds, sizeofcmds, flags = struct.unpack_from("<iIIIII", data, offset + 4)
    commands_end = offset + header + sizeofcmds
    need(ncmds <= MAX_COMMANDS and commands_end <= end_of_slice, "the load commands don't fit the slice")
    digest = hashlib.sha256()
    kept_commands = []
    segments = []
    signature_at = None
    at = offset + header
    for _ in range(ncmds):
        need(at + 8 <= commands_end, "a load command starts past sizeofcmds")
        cmd, cmdsize = struct.unpack_from("<II", data, at)
        need(cmdsize >= 8 and cmdsize % 4 == 0 and at + cmdsize <= commands_end, "a load command runs past sizeofcmds")
        command = bytearray(data[at:at + cmdsize])
        if cmd == LC_SEGMENT_64:
            need(cmdsize >= SEGMENT_64_SIZE, "a 64-bit segment command is too short")
            name = bytes(command[8:24]).rstrip(b"\0").decode("ascii", "replace")
            fileoff, filesize = struct.unpack_from("<QQ", command, 40)
            need(fileoff + filesize <= size, f"segment {name} runs past the slice")
            if name == "__LINKEDIT":
                struct.pack_into("<Q", command, 32, 0)
                struct.pack_into("<Q", command, 48, 0)
            (nsects,) = struct.unpack_from("<I", command, 64)
            need(SEGMENT_64_SIZE + nsects * 80 <= cmdsize, f"segment {name}'s sections run past its command")
            first = min((struct.unpack_from("<I", command, SEGMENT_64_SIZE + n * 80 + 48)[0] for n in range(nsects)), default=0)
            segments.append((name, fileoff, filesize, first))
        elif cmd == LC_SEGMENT:
            need(cmdsize >= SEGMENT_SIZE, "a segment command is too short")
            name = bytes(command[8:24]).rstrip(b"\0").decode("ascii", "replace")
            fileoff, filesize = struct.unpack_from("<II", command, 32)
            need(fileoff + filesize <= size, f"segment {name} runs past the slice")
            if name == "__LINKEDIT":
                struct.pack_into("<I", command, 28, 0)
                struct.pack_into("<I", command, 36, 0)
            (nsects,) = struct.unpack_from("<I", command, 48)
            need(SEGMENT_SIZE + nsects * 68 <= cmdsize, f"segment {name}'s sections run past its command")
            first = min((struct.unpack_from("<I", command, SEGMENT_SIZE + n * 68 + 40)[0] for n in range(nsects)), default=0)
            segments.append((name, fileoff, filesize, first))
        elif cmd == LC_CODE_SIGNATURE:
            need(cmdsize >= LINKEDIT_DATA_SIZE, "the code signature command is too short")
            dataoff, datasize = struct.unpack_from("<II", command, 8)
            need(dataoff + datasize <= size, "the code signature runs past the slice")
            signature_at = dataoff
            at += cmdsize
            continue
        kept_commands.append(bytes(command))
        at += cmdsize
    digest.update(struct.pack("<IiIIII", magic, cputype, cpusubtype, filetype, len(kept_commands), flags))
    for command in kept_commands:
        digest.update(command)
    for name, fileoff, filesize, first_section in segments:
        start, end = fileoff, fileoff + filesize
        if name == "__TEXT" and start == 0:
            need(header + sizeofcmds <= (first_section or header + sizeofcmds) <= end, "__TEXT's sections overlap its load commands")
            start = first_section or header + sizeofcmds
        if name == "__LINKEDIT" and signature_at is not None:
            need(start <= signature_at <= end, "the code signature isn't inside __LINKEDIT")
            end = signature_at
        need(start <= end, f"segment {name} is empty past its header")
        digest.update(name.encode())
        contents = data[offset + start:offset + end]
        if name == "__LINKEDIT":
            contents = contents.rstrip(b"\0")
        digest.update(contents)
    return f"{cputype}:{cpusubtype} {digest.hexdigest()}"


def file_digests(data):
    need(len(data) >= 8, "too short to be a Mach-O")
    (magic,) = struct.unpack_from(">I", data, 0)
    if magic in (FAT_MAGIC, FAT_MAGIC_64):
        (count,) = struct.unpack_from(">I", data, 4)
        need(count > 0, "a universal file with no architectures")
        need(count <= MAX_ARCHS, "too many architectures")
        width = 20 if magic == FAT_MAGIC else 32
        table_end = 8 + count * width
        need(table_end <= len(data), "the architecture table runs past the file")
        slices = []
        for n in range(count):
            at = 8 + n * width
            if magic == FAT_MAGIC:
                cputype, cpusubtype, slice_offset, slice_size, align = struct.unpack_from(">iIIII", data, at)
            else:
                cputype, cpusubtype, slice_offset, slice_size, align, _ = struct.unpack_from(">iIQQII", data, at)
            arch = f"{cputype}:{cpusubtype}"
            need(slice_offset >= table_end, f"the {arch} slice starts inside the arch table")
            need(align <= MAX_ALIGN and slice_offset % (1 << align) == 0, f"the {arch} slice isn't aligned to 2^{align}")
            need(slice_offset + slice_size <= len(data), f"the {arch} slice runs past the file")
            slices.append((slice_offset, slice_size, cputype, cpusubtype))
        ordered = sorted(slices)
        for (first_offset, first_size, *_), (next_offset, *_) in zip(ordered, ordered[1:]):
            need(first_offset + first_size <= next_offset, "two slices overlap")
        seen = set()
        lines = []
        for slice_offset, slice_size, cputype, cpusubtype in slices:
            arch = f"{cputype}:{cpusubtype}"
            need(arch not in seen, f"the {arch} slice is listed twice")
            seen.add(arch)
            line = slice_digest(data, slice_offset, slice_size)
            header_cputype, header_subtype = line.split(" ", 1)[0].split(":")
            need(int(header_cputype) == cputype, f"the arch table says cputype {cputype}, its slice says {header_cputype}")
            need(int(header_subtype) == cpusubtype, f"the arch table says CPU subtype {cpusubtype}, its slice says {header_subtype}")
            lines.append(line)
        return lines
    return [slice_digest(data, 0, len(data))]


def is_macho(path):
    try:
        with open(path, "rb") as handle:
            head = handle.read(4)
    except OSError:
        return False
    return len(head) == 4 and (
        struct.unpack(">I", head)[0] in (FAT_MAGIC, FAT_MAGIC_64)
        or struct.unpack("<I", head)[0] in (MH_MAGIC, MH_MAGIC_64)
    )


def read(path):
    try:
        with open(path, "rb") as handle:
            return handle.read()
    except OSError as problem:
        raise Unreadable(f"couldn't read {path}: {problem}") from problem


def link_line(root, real_root, path):
    relative = os.path.relpath(path, root)
    target = os.readlink(path)
    need(not os.path.isabs(target), f"{relative} points outside {root}: {target}")
    resolved = os.path.realpath(path)
    need(resolved == real_root or resolved.startswith(real_root + os.sep), f"{relative} points outside {root}: {target}")
    need(os.path.exists(path), f"{relative} points at nothing: {target}")
    return f"{relative} -> {target}"


def tree(root):
    lines = []
    real_root = os.path.realpath(root)
    for folder, folders, files in os.walk(root, followlinks=False):
        links = sorted(name for name in folders + files if os.path.islink(os.path.join(folder, name)))
        for name in links:
            lines.append(link_line(root, real_root, os.path.join(folder, name)))
        folders[:] = sorted(name for name in folders if name != "_CodeSignature" and name not in links)
        for name in sorted(files):
            path = os.path.join(folder, name)
            if name in links or not os.path.isfile(path) or not is_macho(path):
                continue
            relative = os.path.relpath(path, root)
            for line in file_digests(read(path)):
                lines.append(f"{relative} {line}")
    need(lines, f"no Mach-O under {root}")
    return lines


def main(argv):
    try:
        if len(argv) == 2 and argv[0] == "--tree":
            print("\n".join(tree(argv[1])))
        elif len(argv) == 1:
            print("\n".join(file_digests(read(argv[0]))))
        else:
            print(__doc__, file=sys.stderr)
            sys.exit(64)
    except Unreadable as problem:
        print(f"macho-code-digest: {problem}", file=sys.stderr)
        sys.exit(2)
    except (OSError, ValueError) as problem:
        print(f"macho-code-digest: {problem}", file=sys.stderr)
        sys.exit(2)
    except struct.error as problem:
        print(f"macho-code-digest: cut short: {problem}", file=sys.stderr)
        sys.exit(2)


if __name__ == "__main__":
    main(sys.argv[1:])
