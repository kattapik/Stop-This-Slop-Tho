# Releasing STST

The release workflow builds Windows x64, macOS Intel and Apple Silicon, and
Linux x64 and ARM64 binaries. Linux binaries use glibc from Ubuntu 24.04 and
require a compatible system. npm packages contain all five binaries; Node is
needed only for the npm wrapper. The Homebrew formula supports macOS.

## One-time setup

1. Create the public GitHub repository `kattapik/homebrew-tap`. Add a dedicated
   SSH deploy key with write access to the tap and save its private key as the
   `HOMEBREW_TAP_SSH_KEY` Actions secret in this repository.
2. Ensure the npm account can publish public packages under `@yoklnwza555123`.
   npm requires a package to exist before configuring Trusted Publishing; see
   the bootstrap instructions below for the first release.
3. Enable GitHub Actions and permit the workflow to create releases. Protect
   release tags and the default branch according to the repository's policy.

## Publish

1. Update `version` in both `Cargo.toml` and `npm/package.json` and update
   `Cargo.lock`; commit and verify those changes.
2. Push an annotated tag `vX.Y.Z` matching both versions. The workflow builds
   and smoke-tests each target, publishes a GitHub Release with checksums,
   then publishes npm and tests and updates the Homebrew tap.
3. Check all jobs and install the published package on representative systems.
   A successful GitHub Release does not imply that npm or Homebrew succeeded.

To retry, rerun failed jobs or run the Release workflow manually with the
existing tag. Existing release assets and npm versions are reused; the tap
update is safe to repeat. If a published release has incomplete or incorrect
assets, publish a new version instead of replacing them. For npm setup failures,
fix Trusted Publishing or account permissions before retrying. For Homebrew,
check the deploy key's access and the tap repository. Do not move a published tag.
The workflow accepts stable `X.Y.Z` versions only and will not downgrade the tap
when retrying an older release.

## Bootstrap npm Trusted Publishing

For a package that does not yet exist, the first workflow run will create the
GitHub Release but its npm job cannot authenticate with Trusted Publishing yet.
Download all five archives from that release into a local `dist` directory, check
their hashes against its `SHA256SUMS`, and run the following from the matching
tag checkout with Python 3.11+ and npm installed:

```sh
python scripts/release.py prepare dist
cd npm
npm login
npm publish --access public
```

This publishes the actual first version and may require npm's interactive 2FA.
Then configure [npm Trusted Publishing](https://docs.npmjs.com/trusted-publishers/)
for `@yoklnwza555123/stst`, GitHub owner `kattapik`, repository
`Stop-This-Slop-Tho`, and workflow `release.yml`, allowing `npm publish`.
The workflow must already exist in the repository. Configure this shortly before
the next release: npm expires an unvalidated configuration after two days.
The next new version validates the configuration through OIDC; retrying the
already-published version skips `npm publish` and does not validate it.
