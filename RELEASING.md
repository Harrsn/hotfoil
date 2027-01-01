# Making a release

1. Set the version in `Cargo.toml`, in `[workspace.package]` and next to each `hotfoil-` crate below it. Run `cargo build`, which updates `Cargo.lock`.
2. Add a part to `CHANGELOG.md` whose heading is the version, such as `## 0.1.0-alpha.1`, or rename `## Unreleased` to it. It becomes the text of the release.
3. Merge that, and wait until CI and macOS are green on `main`.
4. Try the build without a tag, and download the result:

   ```sh
   gh workflow run release.yml --repo Harrsn/hotfoil
   gh run list --workflow release.yml --repo Harrsn/hotfoil --limit 1
   gh run download RUN --repo Harrsn/hotfoil
   ```

5. Tag the commit on `main`, with a `v` in front of the version:

   ```sh
   git switch main
   git pull
   git tag -a v0.1.0-alpha.1 -m "HotFoil 0.1.0-alpha.1"
   git push origin v0.1.0-alpha.1
   ```

   The Release workflow builds every binary and makes a draft that only maintainers see. If the Mac job was cancelled because no machine was free, run that job again: `gh run rerun RUN --failed`.
6. Look at the draft, download a binary and start it. Then publish:

   ```sh
   gh release edit v0.1.0-alpha.1 --repo Harrsn/hotfoil --draft=false
   ```

A version with a `-` in it is marked as a pre-release. Until it is published, a draft can be deleted together with its tag. After that, leave both alone and make another release.
