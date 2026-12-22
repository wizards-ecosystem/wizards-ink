from pathlib import Path

data = Path("data")
words = (data / "notes.txt").read_text(encoding="utf-8").strip().split(" ")
print(f"notes.txt has {len(words)} words")
try:
    (data / "../outside.txt").read_text(encoding="utf-8")
except OSError:
    print("outside.txt is out of reach")
else:
    print("escaped the directory")
