# Publishing the SDK

The four Rust crates and the TSX package share a stable version. Update their manifests, internal dependency requirements, lockfiles and website badge in one PR. Run `just check`, `just test-tsx`, `python3 -B scripts/test_release.py` and `cargo publish --manifest-path crates/Cargo.toml --workspace --locked --dry-run` on a clean commit.

After the PR lands and main CI passes, tag that exact commit. Put the public release notes in the tag annotation.

```sh
git fetch origin main --tags
git merge-base --is-ancestor HEAD origin/main || exit 1
tag="v$(jq -r .version nsh.json)"
python3 scripts/release.py "$tag"
git tag -a --cleanup=whitespace "$tag" -F /path/to/release-notes.md HEAD
git push origin "refs/tags/$tag"
```

[Release](../.github/workflows/release.yml) checks the tag against main CI and package versions. Cargo publishes in dependency order. The workflow checks the crates.io checksums and source commits before creating the GitHub Release.

Each crate must trust GitHub Actions for `realmorrisliu/nsh-ui-sdk`, workflow `release.yml`, environment `release`. Restrict the GitHub environment to tags matching `v*.*.*`. The job uses [crates.io Trusted Publishing](https://crates.io/docs/trusted-publishing/) with a short-lived token.

For a transient failure, re-run the failed jobs on the original tag. Existing crates must match the tagged commit and be unyanked. For a source correction, use a new version and tag.
