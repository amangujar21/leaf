"""Run with Python 3 on Windows. Optional argument is a local EPUB."""
import json
import statistics
import subprocess
import sys
import tempfile
import time
from pathlib import Path

leaf = Path(__file__).resolve().with_name("Leaf.exe")

def run(*args):
    start = time.perf_counter()
    result = subprocess.run(args, capture_output=True, timeout=120, check=True)
    elapsed = (time.perf_counter() - start) * 1000
    if args[0] == leaf:
        print(result.stdout.decode(errors="replace").strip())
    return elapsed

for _ in range(3):
    run(leaf, "--bench-library")
with tempfile.TemporaryDirectory() as work:
    source = Path(work) / "example.html"
    source.write_bytes(b"<html><body><h1>Chapter One</h1><p>Leaf reader test &amp; sample.</p></body></html>")
    results = {"Leaf": [], "Calibre": []}
    for i in range(3):
        results["Leaf"].append(run(leaf, "convert", source, source.with_name(f"test{i}.epub")))
        results["Calibre"].append(run("ebook-convert.exe", source, source.with_name(f"calibre{i}.epub")))
    for name, values in results.items():
        print(name, "median process time (ms)", round(statistics.median(values), 2))
    book = Path(sys.argv[1]).resolve(strict=True) if len(sys.argv)>1 else source.with_name("test0.epub")
    run(leaf, "--bench-reader", book)
    with subprocess.Popen([leaf, "--bench-ready"], stdin=subprocess.PIPE, stdout=subprocess.PIPE) as reader:
        try:
            assert reader.stdout.readline().strip() == b"warm"
            out, _ = reader.communicate((json.dumps(str(book))+"\n").encode(), timeout=30)
            print("Preloaded", out.decode().strip())
            if reader.returncode:
                raise RuntimeError("Reader benchmark failed")
        finally:
            if reader.poll() is None:
                reader.kill()