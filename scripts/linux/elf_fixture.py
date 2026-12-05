import struct

SHT_STRTAB = 3
SHT_GNU_VERNEED = 0x6ffffffe


def _section(kind, offset, size, link=0, info=0, align=1):
    return struct.pack('<IIQQQQIIQQ', 0, kind, 0, 0, offset, size, link, info, align, 0)


def elf_needing(*versions, library='libc.so.6', verneed_size=None, strings_size=None, link=1, first_aux=16, last_aux_next=0, verneed_next=0, need_count=1):
    strings = b'\x00' + library.encode() + b'\x00'
    names = []
    for version in versions:
        names.append(len(strings))
        strings += version.encode() + b'\x00'
    verneed = struct.pack('<HHIII', 1, len(versions), 1, first_aux, verneed_next)
    for index, name in enumerate(names):
        following = last_aux_next if index == len(names) - 1 else 16
        verneed += struct.pack('<IHHII', 0, 0, index + 2, name, following)
    strings_at = 64
    verneed_at = strings_at + len(strings)
    verneed_at += -verneed_at % 4
    sections_at = verneed_at + len(verneed)
    sections_at += -sections_at % 8
    header = (b'\x7fELF' + bytes([2, 1, 1]) + bytes(9)
              + struct.pack('<HHIQQQIHHHHHH', 3, 62, 1, 0, 0, sections_at, 0, 64, 0, 0, 64, 3, 0))
    body = bytearray(header)
    body += strings
    body += bytes(verneed_at - len(body))
    body += verneed
    body += bytes(sections_at - len(body))
    body += bytes(64)
    body += _section(SHT_STRTAB, strings_at, len(strings) if strings_size is None else strings_size)
    body += _section(SHT_GNU_VERNEED, verneed_at, len(verneed) if verneed_size is None else verneed_size, link=link, info=need_count, align=4)
    return bytes(body)
