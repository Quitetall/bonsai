# Releasing Bonsai

Every crate in `crates/` shares one version (`version = "X.Y.Z"` plus `=X.Y.Z` on each
internal dependency). A release is a version-bump pull request, then a tag.

1. Bump every crate and internal dependency to the new version, update `Cargo.lock`, and
   move the `[Unreleased]` section of `CHANGELOG.md` under the new version and date.
   Merge it with green CI.
2. Prove the packaging first if the workflow changed: run `release` with
   `workflow_dispatch` on `main`. It runs everything except the attestations and the
   release itself.
3. Tag the merge commit and push the tag: `git tag -a vX.Y.Z -m vX.Y.Z && git push origin vX.Y.Z`.
   `release.yml` gates (fmt, clippy, test), builds five targets with `cargo auditable`,
   checks the tag against `bonsai --version`, dogfoods `bonsai check`, writes a CycloneDX
   SBOM, attests provenance and the SBOM, and creates the GitHub release. Tags with a
   `-` suffix, and `v0.*`, are marked prerelease.
4. crates.io: stable tags only.
   - **Trusted publishing** (the `crates` job): runs when the repository variable
     `CRATES_TRUSTED_PUBLISHING` is `true` and each crate has a trusted publisher for
     `Quitetall/bonsai`, workflow `release.yml`, environment `crates-io`. It skips
     versions already on crates.io, so a rerun finishes a partial publish.
   - **First publish of a crate** cannot use trusted publishing (crates.io configures it
     per existing crate). Publish from the tag with a token, then configure the publisher:
     `git checkout vX.Y.Z && secrets run -- cargo publish --locked --workspace`.
5. Verify: `gh attestation verify <archive> --repo Quitetall/bonsai` for one archive, and
   `cargo install bonsai-arch --version X.Y.Z` on a clean machine or container.
6. Repin consumers to the new release asset and its sha256.
