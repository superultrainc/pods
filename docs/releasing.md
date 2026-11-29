# Releasing Pods

The steps a maintainer follows to publish a Pods release.

## What a release is

A release is a `v*` tag pushed to `superultrainc/pods`. The release workflow
(`.github/workflows/release.yml`) builds, proves and publishes it.

The tag must be `v` followed by the version the binary prints. `pods --version`
prints `pods 1.0.0` when `crates/daemon/Cargo.toml` says `version = "1.0.0"`,
so that release is tagged `v1.0.0`. The build job fails on any other tag.

Push no release candidate tags. The workflow marks a version with a hyphen as a
prerelease, and the first public tag is `v1.0.0`.

## One time setup

1. Make a key pair that belongs to Pods alone, on your own machine, in a
   folder outside the checkout, so the secret half cannot be committed by
   mistake. The `-W` form has no password, which unattended signing needs.

   ```sh
   cd "$(mktemp -d)"
   minisign -G -W -p pods-release.pub -s pods-release.key
   ```

2. Copy `pods-release.pub` to `packaging/pods-release.pub` in the checkout and
   commit it through a normal pull request. `packaging/verify-release.sh`
   checks every signature against this file.
3. In the repository settings, create an environment named `release`. Allow
   only `v*` tags to deploy to it and make the owner its required reviewer.
4. Store the secret half as the environment secret `PODS_MINISIGN_KEY`, from
   the folder of step 1. Read it from the file, so it never appears on a
   command line.

   ```sh
   gh secret set PODS_MINISIGN_KEY --env release --repo superultrainc/pods < pods-release.key
   ```

5. Keep one offline copy of `pods-release.key` in a password manager, then
   delete the key file from the folder of step 1. Never commit the secret
   half, never paste it into a command line and never share it.

## Before the tag

1. The version in `crates/daemon/Cargo.toml` is the one to release, and it is
   merged to `main`.
2. CI is green on `main` for that commit. The `ci-ok` job of the CI workflow
   sums up every other job.
3. The Omarchy recipe check passes on the x86_64 archive the release workflow
   built for that commit, which is the artifact `pods-x86_64` of its run on
   `main`. The check needs rootless podman and a checkout of Omarchy's package
   repository.

   ```sh
   gh run download <run id> --repo superultrainc/pods --name pods-x86_64 --dir dist
   packaging/ci/omarchy-recipe-check.sh dist/pods-linux-x86_64-1.0.0.tar.zst ../omarchy-pkgs
   ```

## Push the tag and approve it

```sh
git switch main
git pull --ff-only
git tag v1.0.0
git push origin v1.0.0
```

The release workflow runs three jobs.

1. `build` builds both architectures, fails when the tag and the binary
   version disagree, and packs one archive per architecture.
2. `prove` checks each archive's checksum and manifest, then runs the end to
   end tests against the packed binary, the slow ones included on a tag.
3. `publish` waits for approval on the `release` environment. Open the run,
   read what `build` and `prove` did, and approve it.

## What the publish job does

1. Signs both archives with `PODS_MINISIGN_KEY`. The key goes through a file
   only that step can read.
2. Runs `packaging/verify-release.sh`, which checks each archive's SHA-256 and
   its signature against the committed `packaging/pods-release.pub`.
3. Copies `packaging/web-install.sh` to `install.sh`.
4. Attests the archives, their checksums, their signatures and `install.sh`.
5. Publishes the GitHub release with 7 assets. The `gh release create` line
   names three files per architecture, `pods-linux-<arch>-<version>.tar.zst`
   and its `.sha256` and `.minisig`, for `x86_64` and `aarch64`, which makes
   6, plus `install.sh`.

## Check a published release by hand

Run these from the root of the checkout.

```sh
gh release download v1.0.0 --repo superultrainc/pods --dir release-check
cd release-check
sha256sum --check --strict pods-linux-x86_64-1.0.0.tar.zst.sha256
minisign -Vm pods-linux-x86_64-1.0.0.tar.zst -p ../packaging/pods-release.pub
```

`minisign` reads the signature from the `.minisig` file next to the archive.
Repeat the last two lines for `aarch64`.

## How the Omarchy package follows

Omarchy's package repository holds the recipe for the `pods` package, and the
recipe watches this repository's published releases. The watch skips drafts and
prereleases. Once a release is 24 hours old, Omarchy's bot opens the version
bump, builds it and merges it when it is green. Omarchy machines then get it
with `omarchy update`. Nothing here needs doing for that.

## Pull a bad release

Inside the 24 hours, before the bump, take the release out of the watch's sight.
Run one of these two commands, not both. Either mark it as a prerelease:

```sh
gh release edit v1.0.1 --repo superultrainc/pods --prerelease
```

or delete it:

```sh
gh release delete v1.0.1 --repo superultrainc/pods
```

The bot then takes the newest release that has cleared the hold. A prerelease
also drops out of `releases/latest`, which the one line installer in the README
reads. Ship the fix as a new version.
