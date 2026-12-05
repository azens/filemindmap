#!/usr/bin/env python3
"""Package and validate portable releases using only the Python standard library."""

import argparse
import gzip
import hashlib
import os
from pathlib import Path
import re
import shutil
import stat
import struct
import sys
import tarfile
import tempfile
import zipfile
import zlib


CHUNK_SIZE = 1024 * 1024
MACHINES = {"windows": {"x86_64": 0x8664, "arm64": 0xAA64},
            "linux": {"x86_64": 62, "arm64": 183}}
VERSION_PATTERN = re.compile(
    r"(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)"
    r"(?:-[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?"
    r"(?:\+[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?"
)


class ReleaseError(ValueError):
    """An input does not satisfy the portable release contract."""


def version_argument(value):
    if not VERSION_PATTERN.fullmatch(value):
        raise argparse.ArgumentTypeError("version must be a Cargo version, without a v prefix")
    if "-" in value.split("+", 1)[0]:
        prerelease = value.split("+", 1)[0].split("-", 1)[1]
        if any(part.isdigit() and len(part) > 1 and part.startswith("0")
               for part in prerelease.split(".")):
            raise argparse.ArgumentTypeError("numeric prerelease identifiers cannot have leading zeros")
    return value


def archive_name(version, platform, architecture):
    extension = "zip" if platform == "windows" else "tar.gz"
    return f"FileMindMap-{version}-{platform}-{architecture}.{extension}"


def executable_name(platform):
    return "FileMindMap.exe" if platform == "windows" else "filemindmap"


def read_at(source, offset, size, file_size):
    if offset < 0 or size < 0 or offset > file_size or size > file_size - offset:
        raise ReleaseError("executable header or segment extends beyond the file")
    source.seek(offset)
    data = source.read(size)
    if len(data) != size:
        raise ReleaseError("executable changed or was truncated while being read")
    return data


def validate_pe(source, file_size, architecture):
    dos = read_at(source, 0, 64, file_size)
    if dos[:2] != b"MZ":
        raise ReleaseError("Windows executable must have an MZ/PE header")
    pe_offset = struct.unpack_from("<I", dos, 60)[0]
    if pe_offset < 64:
        raise ReleaseError("invalid PE header offset")
    header = read_at(source, pe_offset, 24, file_size)
    if header[:4] != b"PE\0\0":
        raise ReleaseError("Windows executable has no PE signature")
    machine, section_count, _, _, _, optional_size, characteristics = struct.unpack_from(
        "<HHIIIHH", header, 4
    )
    if machine != MACHINES["windows"][architecture]:
        raise ReleaseError(f"PE machine {machine:#x} does not match windows-{architecture}")
    if not characteristics & 0x0002 or characteristics & 0x2000:
        raise ReleaseError("PE file must be an executable, not a DLL")
    if not section_count or section_count > 96 or optional_size < 112:
        raise ReleaseError("invalid PE section count or optional header size")
    optional = read_at(source, pe_offset + 24, optional_size, file_size)
    if struct.unpack_from("<H", optional)[0] != 0x020B:
        raise ReleaseError("Windows executable must be PE32+ (64-bit)")
    entry = struct.unpack_from("<I", optional, 16)[0]
    image_size, headers_size = struct.unpack_from("<II", optional, 56)
    directory_count = struct.unpack_from("<I", optional, 108)[0]
    if directory_count > (optional_size - 112) // 8:
        raise ReleaseError("PE data directories exceed the optional header")
    table_offset = pe_offset + 24 + optional_size
    sections = read_at(source, table_offset, section_count * 40, file_size)
    if not entry or entry >= image_size or not table_offset + len(sections) <= headers_size <= file_size:
        raise ReleaseError("invalid PE entry point, image size, or headers size")
    executable_entry = False
    for offset in range(0, len(sections), 40):
        virtual_size, virtual_address, raw_size, raw_offset = struct.unpack_from(
            "<IIII", sections, offset + 8
        )
        flags = struct.unpack_from("<I", sections, offset + 36)[0]
        if raw_size and (raw_offset < headers_size or raw_offset > file_size
                         or raw_size > file_size - raw_offset):
            raise ReleaseError("PE section data extends outside the executable")
        extent = max(virtual_size, raw_size)
        if virtual_address > image_size or extent > image_size - virtual_address:
            raise ReleaseError("PE section extends outside its loaded image")
        if (flags & 0x20000000 and virtual_address <= entry < virtual_address + extent
                and entry - virtual_address < raw_size):
            executable_entry = True
    if not executable_entry:
        raise ReleaseError("PE entry point is not backed by an executable section")


def validate_elf(source, file_size, architecture):
    header = read_at(source, 0, 64, file_size)
    if header[:7] != b"\x7fELF\x02\x01\x01":
        raise ReleaseError("Linux executable must be a little-endian ELF64 version 1 file")
    (_, file_type, machine, version, entry, program_offset, _, _, header_size,
     program_size, program_count, _, _, _) = struct.unpack("<16sHHIQQQIHHHHHH", header)
    if machine != MACHINES["linux"][architecture]:
        raise ReleaseError(f"ELF machine {machine} does not match linux-{architecture}")
    if file_type not in (2, 3) or version != 1 or header_size != 64:
        raise ReleaseError("ELF file must be an executable or PIE with a valid ELF64 header")
    if program_size != 56 or not 0 < program_count < 0xFFFF or program_offset < 64:
        raise ReleaseError("invalid ELF64 program header table")
    # Read one fixed-size program header at a time, not the executable's contents.
    if program_offset > file_size or program_count * program_size > file_size - program_offset:
        raise ReleaseError("ELF program header table extends beyond the file")
    executable_entry = False
    for index in range(program_count):
        segment = read_at(source, program_offset + index * program_size, program_size, file_size)
        kind, flags, offset, address, _, disk_size, memory_size, alignment = struct.unpack(
            "<IIQQQQQQ", segment
        )
        if offset > file_size or disk_size > file_size - offset:
            raise ReleaseError("ELF segment extends beyond the file")
        if kind != 1:  # PT_LOAD: the loader maps these segments into memory.
            continue
        if memory_size < disk_size:
            raise ReleaseError("ELF load segment has less memory than file data")
        if alignment > 1 and (alignment & (alignment - 1) or offset % alignment != address % alignment):
            raise ReleaseError("invalid ELF load segment alignment")
        if entry and flags & 1 and address <= entry < address + disk_size:
            executable_entry = True
    if not executable_entry:
        raise ReleaseError("ELF entry point is not backed by an executable load segment")


def validate_executable(source, platform, architecture):
    metadata = os.fstat(source.fileno())
    if not stat.S_ISREG(metadata.st_mode):
        raise ReleaseError("executable must be a regular file")
    validator = validate_pe if platform == "windows" else validate_elf
    validator(source, metadata.st_size, architecture)
    source.seek(0)
    return metadata.st_size


def package(args):
    if args.binary.is_symlink():
        raise ReleaseError("binary must not be a symbolic link")
    with args.binary.open("rb") as source:
        size = validate_executable(source, args.os, args.arch)
        args.output.mkdir(parents=True, exist_ok=True)
        destination = args.output / archive_name(args.version, args.os, args.arch)
        complete = False
        # Exclusive creation never replaces an existing release archive.
        with destination.open("xb") as target:
            try:
                if args.os == "windows":
                    info = zipfile.ZipInfo(executable_name(args.os), (1980, 1, 1, 0, 0, 0))
                    info.create_system = 3
                    info.external_attr = (stat.S_IFREG | 0o644) << 16
                    info.compress_type = zipfile.ZIP_DEFLATED
                    info.file_size = size
                    with zipfile.ZipFile(target, "w", compression=zipfile.ZIP_DEFLATED,
                                         compresslevel=9) as archive:
                        with archive.open(info, "w") as member:
                            shutil.copyfileobj(source, member, CHUNK_SIZE)
                else:
                    with gzip.GzipFile(filename="", mode="wb", fileobj=target, mtime=0,
                                       compresslevel=9) as compressed:
                        with tarfile.open(fileobj=compressed, mode="w|", format=tarfile.USTAR_FORMAT) as archive:
                            info = tarfile.TarInfo(executable_name(args.os))
                            info.size = size
                            info.mode = 0o755
                            info.mtime = 0
                            info.uid = info.gid = 0
                            info.uname = info.gname = ""
                            archive.addfile(info, source)
                complete = True
            finally:
                if not complete:
                    # Close before unlinking, including on Windows.
                    target.close()
                    destination.unlink()
    print(destination.resolve())


def extract_zip(archive_path, destination, name):
    with zipfile.ZipFile(archive_path) as archive:
        members = archive.infolist()
        if len(members) != 1:
            raise ReleaseError("ZIP must contain exactly one executable")
        member = members[0]
        mode = member.external_attr >> 16
        if (member.filename != name or member.orig_filename != name or member.is_dir()
                or stat.S_IFMT(mode) not in (0, stat.S_IFREG)
                or member.external_attr & 0x10 or member.flag_bits & 1):
            raise ReleaseError("ZIP must contain only the unencrypted regular root file " + name)
        with archive.open(member) as source, destination.open("xb") as target:
            shutil.copyfileobj(source, target, CHUNK_SIZE)


def extract_tar(archive_path, destination, name):
    with tarfile.open(archive_path, "r:gz") as archive:
        members = archive.getmembers()
        if len(members) != 1:
            raise ReleaseError("tar archive must contain exactly one executable")
        member = members[0]
        if (member.name != name or member.type not in (tarfile.REGTYPE, tarfile.AREGTYPE)
                or member.sparse is not None or member.offset != 0 or member.offset_data != 512):
            raise ReleaseError("tar archive must contain only the regular root file " + name)
        with archive.extractfile(member) as source, destination.open("xb") as target:
            shutil.copyfileobj(source, target, CHUNK_SIZE)


def verify(args):
    expected = archive_name(args.version, args.os, args.arch)
    if args.archive.name != expected:
        raise ReleaseError("archive filename must be " + expected)
    if args.archive.is_symlink() or not args.archive.is_file():
        raise ReleaseError("archive must be a regular file, not a symbolic link")
    if args.output.is_symlink():
        raise ReleaseError("extraction output must not be a symbolic link")
    args.output.mkdir(parents=True, exist_ok=True)
    if any(args.output.iterdir()):
        raise ReleaseError("extraction output directory must be empty")
    destination = args.output / executable_name(args.os)
    complete = False
    try:
        extractor = extract_zip if args.os == "windows" else extract_tar
        extractor(args.archive, destination, executable_name(args.os))
        with destination.open("rb") as source:
            validate_executable(source, args.os, args.arch)
        destination.chmod(0o755 if args.os == "linux" else 0o644)
        complete = True
    finally:
        if not complete:
            destination.unlink(missing_ok=True)
    print(destination.resolve())


def checksums(args):
    expected = {f"FileMindMap-{args.version}-macOS-universal.{extension}"
                for extension in ("zip", "dmg")}
    expected.update(archive_name(args.version, platform, architecture)
                    for platform in MACHINES for architecture in MACHINES[platform])
    present = {path.name for path in args.directory.iterdir()
               if path.name.casefold().startswith("filemindmap-")}
    missing, unexpected = expected - present, present - expected
    if missing or unexpected:
        details = []
        if missing:
            details.append("missing: " + ", ".join(sorted(missing)))
        if unexpected:
            details.append("unexpected: " + ", ".join(sorted(unexpected)))
        raise ReleaseError("release archive set mismatch (" + "; ".join(details) + ")")
    lines = []
    for name in sorted(expected):
        path = args.directory / name
        if path.is_symlink() or not path.is_file():
            raise ReleaseError("release archive must be a regular file: " + name)
        digest = hashlib.sha256()
        with path.open("rb") as source:
            while chunk := source.read(CHUNK_SIZE):
                digest.update(chunk)
        lines.append(f"{digest.hexdigest()}  {name}\n")
    destination = args.directory / "SHA256SUMS.txt"
    temporary = None
    try:
        with tempfile.NamedTemporaryFile(mode="w", encoding="ascii", newline="\n",
                                         dir=args.directory, prefix=".SHA256SUMS-",
                                         delete=False) as target:
            temporary = Path(target.name)
            target.writelines(lines)
        os.replace(temporary, destination)
    finally:
        if temporary is not None:
            temporary.unlink(missing_ok=True)
    print(destination.resolve())


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    for command, description, handler in (
        ("package", "Validate and package a native Windows/Linux executable", package),
        ("verify", "Safely extract and validate a portable release archive", verify),
        ("checksums", "Hash the exact six canonical release archives", checksums),
    ):
        subparser = commands.add_parser(command, help=description)
        subparser.add_argument("--version", required=True, type=version_argument)
        if command == "checksums":
            subparser.add_argument("--directory", required=True, type=Path)
        else:
            subparser.add_argument("--os", required=True, choices=tuple(MACHINES))
            subparser.add_argument("--arch", required=True, choices=("x86_64", "arm64"))
            subparser.add_argument("--binary" if command == "package" else "--archive",
                                   required=True, type=Path)
            subparser.add_argument("--output", required=True, type=Path)
        subparser.set_defaults(handler=handler)
    args = parser.parse_args()
    try:
        args.handler(args)
    except (OSError, ReleaseError, zipfile.BadZipFile, zipfile.LargeZipFile,
            tarfile.TarError, EOFError, zlib.error) as error:
        print(f"release.py: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
