from pathlib import Path

pages = Path("pages")
for name in (pages / "index.txt").read_text(encoding="utf-8").splitlines():
    try:
        words = (pages / name).read_text(encoding="utf-8").strip().split(" ")
        print(f"{name}: {len(words)} words")
    except OSError:
        print(f"{name}: refused")
