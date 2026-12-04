import re
import sys
from pathlib import Path

# Regex for common error suppression comments
# Python: type: ignore, noqa, pyright: ignore, pylint: disable
# JS/TS: eslint-disable, @ts-ignore, @ts-nocheck
SUPPRESSION_PATTERNS = [
    re.compile(r"#\s*(ruff:|pyright:)?\s*noqa", re.IGNORECASE),
    re.compile(r"#\s*type:\s*ignore", re.IGNORECASE),
    re.compile(r"#\s*pylint:\s*disable", re.IGNORECASE),
    re.compile(r"eslint-disable", re.IGNORECASE),
    re.compile(r"@ts-(ignore|nocheck)", re.IGNORECASE),
]

# Rust suppresses lint warnings with attributes instead of comments. `#[allow]`
# is forbidden outright (clippy::allow_attributes enforces the same rule); an
# `#[expect]` must carry a `reason` so the justification is reviewable.
RUST_ALLOW_PATTERN = re.compile(r"#!?\[\s*allow\s*\(")
RUST_UNSAFE_PATTERN = re.compile(r"\bunsafe\b\s*(?:\{|fn\b|impl\b|trait\b|extern\b)")

# Files/Directories to ignore
IGNORE_PATHS = {
    ".git",
    ".venv",
    "node_modules",
    "dist",
    "target",
    "__pycache__",
    "uv.lock",
    "package-lock.json",
    "CONTRIBUTING.md",
    "AGENTS.md",
    "scripts/check_suppression_comments.py",
}


def should_ignore(path: Path) -> bool:
    # Convert to posix string for consistent comparison
    path_str = str(path.as_posix())

    # Check if the path itself is in IGNORE_PATHS
    if path_str in IGNORE_PATHS or path.name in IGNORE_PATHS:
        return True

    # Check if any parent directory is in IGNORE_PATHS
    return any(part in IGNORE_PATHS for part in path.parts)


def _expect_attribute_has_reason(content: str, start: int) -> bool:
    """Whether the `#[expect(` attribute starting at `start` names a reason."""
    depth = 0
    for index in range(start, len(content)):
        char = content[index]
        if char == "(":
            depth += 1
        elif char == ")":
            depth -= 1
            if depth == 0:
                attribute = content[start:index]
                return re.search(r"\breason\s*=", attribute) is not None
    return False


def check_rust(file_path: Path, content: str) -> int:
    """Rust-specific suppression checks: allow, expect without reason, unsafe."""
    errors = 0
    lines = content.splitlines()
    for number, line in enumerate(lines, 1):
        stripped = line.lstrip()
        if stripped.startswith("//"):
            continue
        if RUST_ALLOW_PATTERN.search(line):
            print(f"Error: `#[allow]` is forbidden in {file_path}:{number}")
            print('  Use `#[expect(lint, reason = "...")]` with a justification.')
            errors += 1
        if RUST_UNSAFE_PATTERN.search(line):
            previous = lines[number - 2].strip() if number >= 2 else ""
            if "SAFETY:" not in line and "SAFETY:" not in previous:
                print(f"Error: `unsafe` without a SAFETY comment in {file_path}:{number}")
                errors += 1
    for match in re.finditer(r"#!?\[expect\(", content):
        if _expect_attribute_has_reason(content, match.start()):
            continue
        number = content.count("\n", 0, match.start()) + 1
        print(f"Error: `#[expect]` without `reason` in {file_path}:{number}")
        errors += 1
    return errors


def check_file(file_path: Path) -> int:
    errors = 0
    try:
        content = file_path.read_text(encoding="utf-8")
        if file_path.suffix.lower() == ".rs":
            errors += check_rust(file_path, content)
        for i, line in enumerate(content.splitlines(), 1):
            for pattern in SUPPRESSION_PATTERNS:
                if pattern.search(line):
                    print(f"Error: Suppression comment found in {file_path}:{i}")
                    print(f"  Line: {line.strip()}")
                    errors += 1
                    break
    except (UnicodeDecodeError, PermissionError):
        # Skip binary files or inaccessible files
        pass
    return errors


def main():
    total_errors = 0
    files_to_check = sys.argv[1:]

    if not files_to_check:
        # If no files provided, check current directory recursively
        for path in Path().rglob("*"):
            if path.is_file() and not should_ignore(path):
                total_errors += check_file(path)
    else:
        for file_arg in files_to_check:
            path = Path(file_arg)
            if path.is_file() and not should_ignore(path):
                total_errors += check_file(path)

    if total_errors > 0:
        print(f"\nTotal errors found: {total_errors}")
        sys.exit(1)
    else:
        print("No suppression comments found.")
        sys.exit(0)


if __name__ == "__main__":
    main()
