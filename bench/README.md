# Benchmarks

`cargo bench -p hotfoil-compiler` compiles one generated 10 KB page in memory, as plain elements and with a component for each section, and then a small page that loops over 10 KB of data. The pages are built in `crates/hotfoil-compiler/benches/compile.rs`.

`cargo bench -p hotfoil` measures the time from saving a page to the reload event arriving, through the real binary, file watcher and socket. It includes the 5 ms debounce.

`bench/compare/run.py` builds the same blog with HotFoil, Hugo and Zola. It writes the content in each tool's own format and stops if any page differs in text, elements or links. The [Compare workflow](../.github/workflows/compare.yml) runs it with pinned versions on a GitHub runner.

Cold means that the output directory and the tool's caches were deleted before each run.

Result from December 2026, 1,000 posts and one list, 20 runs each, on the 4 cores (AMD EPYC 9V45) of a GitHub runner:

| | Cold median | Cold p95 | Warm median | Warm p95 |
|---|---|---|---|---|
| HotFoil | 102 ms | 106 ms | 137 ms | 140 ms |
| Zola 0.23.2 | 166 ms | 169 ms | 206 ms | 216 ms |
| Hugo 0.171.0 | 279 ms | 294 ms | 327 ms | 377 ms |

This is one small, text-only site. It says nothing about large ones, or about those with images or syntax highlighting. In a warm build, the old output is still there and has to be replaced.

`bench/load/run.py` puts the production server under load over HTTP/2 with TLS and HTTP/1.1, and loads the sites again in the middle of each round. It fails if any request does, or if memory keeps growing. `--minutes 1440` is the exit test of Phase 4. Version 0.1.0-alpha.1 passed it on December 28, 2026. It has run for 1440 minutes, on 4 cores (Intel Core i5-6600T at 2.70 GHz) shared with the load generator: 4.49 billion requests, none failed, and memory stayed at 19.4 MB.

Published comparisons of static site generators contradict each other, and content, versions and caching often differ between them. Ours follow these rules:

- Every tool renders the same content to equivalent HTML, and a script checks that it did.
- Tool versions, hardware, operating system and exact commands are recorded with the results.
- Cold and warm builds are reported separately, as a median and a 95th percentile over at least 20 runs.
- Results we lose are published too.
