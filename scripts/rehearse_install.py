"""Run the first-project guide against an extracted release, outside the checkout."""

import argparse
from pathlib import Path
import subprocess
import tempfile


def rehearse(toolchain: Path) -> None:
    toolchain = toolchain.resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix="wizzy first project ") as scratch:
        root = Path(scratch)
        home = root / "home"
        home.mkdir()
        env = {"HOME": str(home), "PATH": str(toolchain / "bin"), "TMPDIR": str(root)}
        wzi = toolchain / "bin" / "wzi"

        def run(cwd, *args, stdin=b""):
            return subprocess.run(args, cwd=cwd, env=env, check=True, input=stdin, stdout=subprocess.PIPE).stdout

        # Only the compiler written in Wizzy has this command.
        source = b"fn main() {}\n"
        if run(root, wzi, "internal", "fmt", stdin=source) != source:
            raise ValueError("the installed wzi is not the compiler written in Wizzy")

        run(root, wzi, "new", "hello_wizzy")
        project = root / "hello_wizzy"
        run(project, wzi, "fmt", "--check")
        run(project, wzi, "check", "--deny-warnings")
        tests = run(project, wzi, "test", "--deny-all")
        if b"test result: ok. 1 passed; 0 failed" not in tests:
            raise ValueError("the generated project's test did not pass")

        run(project, wzi, "skill", "install", "--claude")
        run(project, wzi, "skill", "install", "--codex")
        for name in ("SKILL.md", "references/language.md", "references/tooling.md"):
            expected = run(project, wzi, "skill", "show", name)
            for parent in (".claude", ".agents"):
                installed = project / parent / "skills" / "wizzy-language" / name
                if not expected.strip() or installed.read_bytes() != expected:
                    raise ValueError(f"{installed.relative_to(project)} differs from wzi skill show")

        if run(project, wzi, "run", "--allow", "io") != b"Hello, Wizzy!\n":
            raise ValueError("the generated program printed the wrong greeting")
        native = root / "native-hello"
        run(project, wzi, "build", "src/main.wzi", "-o", str(native))
        if run(root, str(native)) != b"Hello, Wizzy!\n":
            raise ValueError("the native executable printed the wrong greeting")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("toolchain", type=Path)
    arguments = parser.parse_args()
    rehearse(arguments.toolchain)
