# Benchmarks

`cargo bench -p hotfoil-compiler` compiles one generated 10 KB page in memory, as plain elements and with a component for each section, and then a small page that loops over 10 KB of data. The pages are built in `crates/hotfoil-compiler/benches/compile.rs`.

`cargo bench -p hotfoil` measures the time from saving a page to the reload event arriving, through the real binary, file watcher and socket. It includes the 5 ms debounce.

`bench/compare/run.py` builds the same blog with HotFoil, Hugo and Zola. It writes the content in each tool's own format and stops if any page differs in text, elements or links. The [Compare workflow](../.github/workflows/compare.yml) runs it with pinned versions on a GitHub runner.

Cold means that the output directory and the tool's caches were deleted before each run.

Published comparisons of static site generators contradict each other, and content, versions and caching often differ between them. Ours follow these rules:

- Every tool renders the same content to equivalent HTML, and a script checks that it did.
- Tool versions, hardware, operating system and exact commands are recorded with the results.
- Cold and warm builds are reported separately, as a median and a 95th percentile over at least 20 runs.
- Results we lose are published too.
