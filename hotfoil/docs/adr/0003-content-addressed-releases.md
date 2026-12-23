# 0003: Content-addressed releases

**Status:** accepted, December 2026

## Context

Deploys have to be instant, atomic and reversible, and should upload only what changed.

## Options

- **Directory plus symlink swap.** Simple and familiar. Uploads whole files again, and duplicates unchanged files in every release.
- **Content-addressed blobs plus a manifest.** Deduplicates across releases and makes rollback a pointer change. Needs garbage collection.
- **A single archive per release.** Easy to move around. Every deploy uploads everything.

## Decision

Content-addressed blobs with a manifest per release, hashed with BLAKE3.

## Consequences

- The build cache, `ETag` values, deploy deltas and replica sync all use the same hashes.
- Garbage collection must never remove a blob that a retained release refers to. This gets property tests in Phase 5.
- The store is not browsable as a directory of files. `hotfoil build` still writes an ordinary `dist/` for other hosts.
