# Release hunk

The [release workflow](.github/workflows/release.yml) runs when you push a
new tag such as `v0.1.0`. The tagged commit must be on `main`, and the tag
must match `v` followed by the version in `Cargo.toml`.

## Prepare the release

1. Confirm that GitHub has immutable releases enabled under **Settings →
   General → Releases**. An administrator can also check the setting with
   `gh api repos/jprochazk/hunk/immutable-releases --jq .enabled`.
2. Set `package.version` in `Cargo.toml` to the desired version. For the
   first release, keep `0.1.0`. Run `cargo check` to refresh `Cargo.lock`.
   The Nix flake and Cargo Binstall read the version from the manifest.
3. Run the checks below from the repository root.
4. Commit the changes and push them to `main` before pushing the tag.

```sh
cargo test --release --locked
cargo build --release --locked
python3 tests/terminal.py
actionlint
zizmor --persona auditor .github/workflows
nix build --no-link
```

## Publish

Fetch the remote state and confirm that the commit you intend to release
is at the tip of `origin/main`. Replace the example tag for later releases.

```sh
tag=v0.1.0
git fetch origin main --tags
git log -1 origin/main
git tag -a "$tag" origin/main -m "$tag"
git push origin "refs/tags/$tag"
```

Watch the [Release workflow](https://github.com/jprochazk/hunk/actions/workflows/release.yml).
GitHub Actions tests and builds hunk on x86-64 Linux and Apple silicon.
After both builds pass, the publish job generates `SHA256SUMS` and signs
build provenance for both archives and the checksum file. The GitHub CLI
uploads all three assets to a draft before publishing the release.

GitHub locks the tag and assets at publication and issues a release
attestation. The workflow uses the built-in GitHub token and GitHub OIDC.
It does not need a personal token, a signing key, or a crates.io account.

## Verify the release

Run these commands from the checkout with a recent GitHub CLI:

```sh
gh release verify "$tag"
dir=$(mktemp -d)
gh release download "$tag" --dir "$dir"
for asset in "$dir"/*.tar.gz "$dir/SHA256SUMS"; do
  gh release verify-asset "$tag" "$asset"
  gh attestation verify "$asset" -R jprochazk/hunk \
    --signer-workflow jprochazk/hunk/.github/workflows/release.yml \
    --source-ref "refs/tags/$tag"
done
```

Test the [installation commands](README.md#install) on a supported platform.
Cargo Binstall reads the version from the default branch, so keep that
version aligned with the latest release.

## Recover from failure

If a build fails before publication, fix the cause and rerun the workflow
for the same commit. If an upload left a draft, delete only the draft before
retrying. Keep the tag. If a fix requires a new commit or the release is
already public, bump the version and push a new tag. Never move a published tag.
