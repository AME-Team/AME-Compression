"""Validate binary image, font and XML assets.

Every finding is an error:

* PNG: signature, IHDR first, chunk CRCs, IEND terminator, no trailing bytes.
* ICO: header, non-empty directory, in-range image offsets and sizes, and a
  recognisable PNG or DIB payload for each entry.
* SVG: well-formed XML, `svg` root, no `<script>`, no `on*` attributes and no
  `javascript:` URLs.
* WOFF2: `wOF2` signature, declared length matches the file, tables present.
* XML: well-formed XML document.
"""

from __future__ import annotations

import sys
import zlib
from pathlib import Path
from xml.etree import ElementTree as ET

PNG_SIGNATURE = b"\x89PNG\r\n\x1a\n"
PNG_IHDR_LENGTH = 13
PNG_MAX_DIMENSION = 16384
ICO_HEADER = 6
ICO_ENTRY = 16
ICO_DIB_MIN_LENGTH = 4
ICO_DIB_HEADER_SIZE = 40
WOFF2_HEADER = 48
EVENT_ATTRIBUTE_MIN_LENGTH = 2
ASSET_SUFFIXES = frozenset({".ico", ".png", ".svg", ".woff2", ".xml"})


def _u16(raw: bytes, offset: int) -> int:
    """Read a little-endian unsigned 16-bit integer."""
    return int.from_bytes(raw[offset : offset + 2], "little")


def _u32(raw: bytes, offset: int) -> int:
    """Read a little-endian unsigned 32-bit integer."""
    return int.from_bytes(raw[offset : offset + 4], "little")


def _u32_be(raw: bytes, offset: int) -> int:
    """Read a big-endian unsigned 32-bit integer."""
    return int.from_bytes(raw[offset : offset + 4], "big")


def png_errors(path: Path, raw: bytes) -> list[str]:
    """Validate a PNG stream (signature, IHDR, CRCs, IEND)."""
    errors: list[str] = []
    if not raw.startswith(PNG_SIGNATURE):
        return [f"{path}: missing PNG signature"]
    position = len(PNG_SIGNATURE)
    saw_ihdr = False
    saw_iend = False
    chunk_index = 0
    while position < len(raw):
        if position + 8 > len(raw):
            errors.append(f"{path}: truncated PNG chunk header")
            break
        length = _u32_be(raw, position)
        chunk_type = raw[position + 4 : position + 8]
        end = position + 12 + length
        if end > len(raw):
            errors.append(f"{path}: truncated PNG chunk {chunk_type!r}")
            break
        data = raw[position + 8 : position + 8 + length]
        stored_crc = _u32_be(raw, position + 8 + length)
        computed_crc = zlib.crc32(chunk_type + data) & 0xFFFFFFFF
        if stored_crc != computed_crc:
            errors.append(f"{path}: CRC mismatch in PNG chunk {chunk_type!r}")
        if chunk_index == 0:
            if chunk_type != b"IHDR" or length != PNG_IHDR_LENGTH:
                errors.append(f"{path}: PNG must start with an IHDR chunk of 13 bytes")
            else:
                saw_ihdr = True
                width = _u32_be(data, 0)
                height = _u32_be(data, 4)
                if (
                    width == 0
                    or height == 0
                    or width > PNG_MAX_DIMENSION
                    or height > PNG_MAX_DIMENSION
                ):
                    errors.append(f"{path}: invalid PNG dimensions {width}x{height}")
        if chunk_type == b"IEND":
            saw_iend = True
            if end != len(raw):
                errors.append(f"{path}: trailing bytes after PNG IEND")
            break
        position = end
        chunk_index += 1
    if not saw_ihdr:
        errors.append(f"{path}: missing PNG IHDR")
    if not saw_iend:
        errors.append(f"{path}: missing PNG IEND")
    return errors


def ico_errors(path: Path, raw: bytes) -> list[str]:
    """Validate an ICO container and its directory entries."""
    errors: list[str] = []
    if len(raw) < ICO_HEADER:
        return [f"{path}: truncated ICO header"]
    if _u16(raw, 0) != 0 or _u16(raw, 2) != 1:
        return [f"{path}: invalid ICO header"]
    count = _u16(raw, 4)
    if count == 0:
        return [f"{path}: ICO contains no images"]
    directory_end = ICO_HEADER + ICO_ENTRY * count
    if directory_end > len(raw):
        return [f"{path}: ICO directory exceeds file size"]
    for index in range(count):
        offset = ICO_HEADER + ICO_ENTRY * index
        size = _u32(raw, offset + 8)
        image_offset = _u32(raw, offset + 12)
        if size == 0:
            errors.append(f"{path}: ICO entry {index} has an empty payload")
            continue
        if image_offset < directory_end or image_offset + size > len(raw):
            errors.append(f"{path}: ICO entry {index} payload is out of range")
            continue
        payload = raw[image_offset : image_offset + size]
        is_png = payload.startswith(PNG_SIGNATURE)
        is_dib = len(payload) >= ICO_DIB_MIN_LENGTH and _u32(payload, 0) >= ICO_DIB_HEADER_SIZE
        if not is_png and not is_dib:
            errors.append(f"{path}: ICO entry {index} is neither PNG nor DIB")
    return errors


def woff2_errors(path: Path, raw: bytes) -> list[str]:
    """Validate the WOFF2 header."""
    if len(raw) < WOFF2_HEADER or raw[:4] != b"wOF2":
        return [f"{path}: missing WOFF2 signature"]
    errors: list[str] = []
    declared_length = _u32_be(raw, 8)
    if declared_length != len(raw):
        errors.append(f"{path}: WOFF2 declared length {declared_length} != {len(raw)}")
    if _u16(raw, 12) == 0:
        errors.append(f"{path}: WOFF2 declares no tables")
    return errors


def _local_name(qualified: str) -> str:
    """Strip an XML namespace from a qualified name."""
    return qualified.rsplit("}", 1)[-1].lower()


def svg_errors(path: Path, raw: bytes) -> list[str]:
    """Validate an SVG document and reject active content."""
    try:
        root = ET.fromstring(raw.decode("utf-8"))
    except (UnicodeDecodeError, ET.ParseError) as exc:
        return [f"{path}: invalid SVG XML: {exc}"]
    if _local_name(root.tag) != "svg":
        return [f"{path}: SVG root element is {root.tag!r}"]
    errors: list[str] = []
    for element in root.iter():
        if _local_name(element.tag) == "script":
            errors.append(f"{path}: <script> is forbidden in SVG")
        for name, value in element.attrib.items():
            attribute = _local_name(name)
            if attribute.startswith("on") and len(attribute) > EVENT_ATTRIBUTE_MIN_LENGTH:
                errors.append(f"{path}: event attribute {name!r} is forbidden in SVG")
            lowered = value.lower().replace(" ", "")
            if "javascript:" in lowered or "data:text/html" in lowered:
                errors.append(f"{path}: active URL in attribute {name!r} is forbidden in SVG")
    return errors


def xml_errors(path: Path, raw: bytes) -> list[str]:
    """Validate that an XML document is well-formed UTF-8."""
    try:
        ET.fromstring(raw.decode("utf-8"))
    except (UnicodeDecodeError, ET.ParseError) as exc:
        return [f"{path}: invalid XML: {exc}"]
    return []


def check_file(path: Path) -> list[str]:
    """Return asset validation errors for one file."""
    try:
        raw = path.read_bytes()
    except OSError as exc:
        return [f"{path}: cannot read: {exc}"]
    suffix = path.suffix.lower()
    validators = {
        ".png": png_errors,
        ".ico": ico_errors,
        ".woff2": woff2_errors,
        ".svg": svg_errors,
        ".xml": xml_errors,
    }
    validator = validators.get(suffix)
    return validator(path, raw) if validator is not None else []


def main(argv: list[str]) -> int:
    """Validate every given asset and fail on any finding."""
    targets: list[str] = argv or [
        str(path)
        for path in sorted(Path.cwd().rglob("*"))
        if path.is_file() and path.suffix.lower() in ASSET_SUFFIXES
    ]
    errors: list[str] = []
    checked = 0
    for raw in targets:
        path = Path(raw)
        if not path.is_file() or path.suffix.lower() not in ASSET_SUFFIXES:
            continue
        checked += 1
        errors.extend(check_file(path))
    if errors:
        for error in errors:
            print(error, file=sys.stderr)
        return 1
    print(f"validated {checked} asset files")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
