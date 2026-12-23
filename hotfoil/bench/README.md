# Benchmarks

Phase 1 adds in-process compiler benchmarks. Phase 2 adds the comparison with Hugo and Zola.

Published comparisons of static site generators contradict each other, and content, versions and caching often differ between them. Ours follow these rules:

- Every tool renders the same content to equivalent HTML, and a script checks that it did.
- Tool versions, hardware, operating system and exact commands are recorded with the results.
- Cold and warm builds are reported separately, as a median and a 95th percentile over at least 20 runs.
- Results we lose are published too.
