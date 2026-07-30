# Release update signing prerequisite

Stable and preview publishing run only on the `axis-release-signer` self-hosted runner label and fail closed until their protected GitHub environments are backed by runners that inherit an already-open Ed25519 private-key file descriptor. The key is never a GitHub secret, environment value, repository file, artifact, cache, or command argument.

Configure these environment variables (metadata only):

- `stable-release-signing`: `STABLE_UPDATE_SIGNING_KEY_FD`, `STABLE_UPDATE_SIGNING_PUBLIC_KEY_PATH`, `STABLE_UPDATE_SIGNING_KEY_ID`
- `preview-release-signing`: `PREVIEW_UPDATE_SIGNING_KEY_FD`, `PREVIEW_UPDATE_SIGNING_PUBLIC_KEY_PATH`, `PREVIEW_UPDATE_SIGNING_KEY_ID`

The public-key paths must name administrator-pinned PEM public keys on the runner. Key IDs and keys must be distinct by channel. The runner wrapper must open the protected private key read-only, clear close-on-exec for the configured FD, and close it after the job. Do not configure a private-key path or private-key contents in Actions. The matching reviewed public keys and durable admission sequences must also be compiled into `production_update_key_policies`; release/update admission intentionally remains disabled while that policy is empty.

Stable anti-rollback sequences use `major * 1,000,000,000,000 + minor * 1,000,000 + patch`, with minor and patch limited to 999,999 and major limited to 18,446,743 so the result remains within `uint64`. Preview uses the channel-specific, monotonically increasing `github.run_number`; do not recreate or reset the Preview workflow's run-number history. Both workflows reject zero or unavailable sequences.
